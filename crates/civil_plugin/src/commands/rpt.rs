// SPDX-License-Identifier: GPL-3.0-or-later
//! The Reports section (Civil 3D's Toolbox reports): `RD_REPORTS`, a
//! page-based dialog that picks any report, and the `RD_RPT…` reports.
//! Each report is built by [`civil_engine::report_sources`] (or here, for
//! what only the plugin's project knows), written by [`crate::rptout`] as
//! CSV and a printable HTML page in `reports/`, and optionally drawn as a
//! table.
//!
//! Every `RD_RPT…` command takes the same typed options:
//! `RD_RPT… [object] [WITH=] [ALIGN=] [GROUP=] [SURF=] [FROM=] [TO=]
//! [STEP=] [RANGES=] [BREAKS=] [OUT=both|csv|html] [TABLE=yes] [AT=x:y]`.
//! Bare, it opens [`ReportsDialog`] on that report.

use super::*;
use civil_engine::corridor::{CorridorData, CorridorSection};
use civil_engine::report::{Cell, ColKind, Report};
use civil_engine::report_sources::{self as src, Meta, Range};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

use crate::rptout::{self, Output};

/// The Reports tab's groups, in the dialog's first page order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cat {
    Alignments,
    Profiles,
    Corridors,
    Sections,
    Surfaces,
    Points,
    Hydraulics,
    PipeNetworks,
    Parcels,
    Survey,
    Project,
}

impl Cat {
    pub(crate) const ALL: [Cat; 11] = [Cat::Alignments, Cat::Profiles, Cat::Corridors, Cat::Sections, Cat::Surfaces, Cat::Points, Cat::Hydraulics, Cat::PipeNetworks, Cat::Parcels, Cat::Survey, Cat::Project];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Cat::Alignments => "Alignments",
            Cat::Profiles => "Profiles",
            Cat::Corridors => "Corridors",
            Cat::Sections => "Sections & Volumes",
            Cat::Surfaces => "Surfaces",
            Cat::Points => "Points",
            Cat::Hydraulics => "Hydraulics",
            Cat::PipeNetworks => "Pipe Networks",
            Cat::Parcels => "Parcels",
            Cat::Survey => "Survey",
            Cat::Project => "Project",
        }
    }

    /// What the dialog's object list holds for this group.
    fn object(self) -> Obj {
        match self {
            Cat::Alignments => Obj::Alignment,
            Cat::Profiles => Obj::Profile,
            Cat::Corridors => Obj::Corridor,
            Cat::Sections => Obj::Alignment,
            Cat::Surfaces => Obj::Surface,
            Cat::Points => Obj::Points,
            Cat::Hydraulics => Obj::River,
            Cat::PipeNetworks => Obj::PipeNet,
            Cat::Parcels => Obj::None,
            Cat::Survey => Obj::None,
            Cat::Project => Obj::None,
        }
    }
}

/// The object a report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Obj {
    None,
    Alignment,
    Profile,
    Corridor,
    MassHaul,
    Surface,
    Points,
    River,
    PipeNet,
}

/// One report of the Reports tab: its command, group and label. `new`
/// reports are this module's; the others are the older report commands,
/// which [`ReportsDialog`] runs fully typed on the chosen object.
pub(crate) struct Def {
    pub(crate) cmd: &'static str,
    pub(crate) cat: Cat,
    pub(crate) label: &'static str,
    obj: Obj,
    pub(crate) new: bool,
    /// The report file's suffix (`<object>_<suffix>.csv`).
    suffix: &'static str,
}

impl Def {
    /// Whether the report reads a station range (From / To).
    fn stations(&self) -> bool {
        matches!(self.cmd, "RD_RPTPOINTSTAOFF" | "RD_RPTPROFDIFF" | "RD_RPTSLOPESTAKE" | "RD_RPTPOINTCODES" | "RD_RPTSHAPEAREAS" | "RD_RPTLINKS")
    }

    /// Whether the report samples at an interval.
    fn interval(&self) -> bool {
        self.cmd == "RD_RPTPROFDIFF"
    }

    /// Whether the report splits a surface into ranges.
    fn bands(&self) -> bool {
        matches!(self.cmd, "RD_RPTELEVBANDS" | "RD_RPTSLOPEBANDS")
    }

    /// The title of the dialog its own button opens. It starts with the
    /// button's label, as every dialog's title does: the report's fuller
    /// name when that starts with the label (`Slope Stake Report`), else
    /// the label, with its menu before a one-word label that only reads
    /// inside it (`Project: Inventory`, `Corridors: Regions`).
    fn title(&self) -> String {
        let name = self.label.split(" (").next().unwrap_or(self.label);
        let Some(p) = civil_ribbon::place_of(self.cmd) else { return name.to_string() };
        let label = p.label.trim_end_matches('\u{2026}');
        match &p.menu {
            _ if name.starts_with(label) => name.to_string(),
            Some(menu) if !label.contains(' ') => format!("{menu}: {label}"),
            _ => label.to_string(),
        }
    }
}

impl Obj {
    /// The label of the list that picks one.
    fn label(self) -> &'static str {
        match self {
            Obj::Alignment => "Alignment:",
            Obj::Profile => "Profile:",
            Obj::Corridor => "Corridor:",
            Obj::Surface => "Surface:",
            Obj::Points => "Points:",
            Obj::River => "River:",
            Obj::PipeNet => "Pipe network:",
            Obj::MassHaul | Obj::None => "Object:",
        }
    }
}

const fn d(cmd: &'static str, cat: Cat, label: &'static str, obj: Obj, suffix: &'static str) -> Def {
    Def { cmd, cat, label, obj, new: true, suffix }
}

const fn old(cmd: &'static str, cat: Cat, label: &'static str) -> Def {
    Def { cmd, cat, label, obj: Obj::None, new: false, suffix: "" }
}

/// Every report, by group, in the ribbon's and the dialog's order.
pub(crate) const DEFS: &[Def] = &[
    old("RD_ALIGNREPORT", Cat::Alignments, "Alignment Reports (PI, elements, stations)"),
    d("RD_RPTSTAEQ", Cat::Alignments, "Station Equations", Obj::Alignment, "StationEquations"),
    d("RD_RPTSPEEDS", Cat::Alignments, "Design Speeds", Obj::Alignment, "DesignSpeeds"),
    d("RD_RPTSUPER", Cat::Alignments, "Superelevation Stations", Obj::Alignment, "SuperStations"),
    d("RD_RPTPOINTSTAOFF", Cat::Alignments, "Points Station/Offset", Obj::Alignment, "PointStaOff"),
    d("RD_RPTCURVES", Cat::Alignments, "Curves Only", Obj::Alignment, "Curves"),
    d("RD_RPTCROSSINGS", Cat::Alignments, "Alignment Crossings", Obj::Alignment, "Crossings"),
    old("RD_STAKEOUT", Cat::Alignments, "Stakeout Report"),
    old("RD_PROFREPORT", Cat::Profiles, "Profile Reports (PVI, stations, curves)"),
    d("RD_RPTGRADEBREAKS", Cat::Profiles, "Grade Breaks", Obj::Profile, "GradeBreaks"),
    d("RD_RPTPROFDIFF", Cat::Profiles, "Profile Difference", Obj::Profile, "ProfileDiff"),
    old("RD_SIGHTDIST", Cat::Profiles, "Sight Distance"),
    d("RD_RPTSLOPESTAKE", Cat::Corridors, "Slope Stake Report", Obj::Corridor, "SlopeStake"),
    d("RD_RPTPOINTCODES", Cat::Corridors, "Point Codes / Feature Lines", Obj::Corridor, "PointCodes"),
    d("RD_RPTREGIONS", Cat::Corridors, "Corridor Regions", Obj::Corridor, "Regions"),
    d("RD_RPTSHAPEAREAS", Cat::Corridors, "Link and Shape Areas", Obj::Corridor, "ShapeAreas"),
    d("RD_RPTLINKS", Cat::Corridors, "Corridor Links", Obj::Corridor, "Links"),
    d("RD_RPTCORRSUMMARY", Cat::Corridors, "Corridor Summary", Obj::Corridor, "Summary"),
    d("RD_RPTCURBRETURNS", Cat::Corridors, "Curb Returns (intersections, cul-de-sacs)", Obj::None, "CurbReturns"),
    old("RD_SECTIONREPORT", Cat::Sections, "Section Points"),
    old("RD_VOLUMES", Cat::Sections, "Earthwork (cumulative volumes)"),
    old("RD_QUANTITIES", Cat::Sections, "Material Quantities"),
    d("RD_RPTMASSHAUL", Cat::Sections, "Mass Haul Table", Obj::MassHaul, "MassHaulTable"),
    d("RD_RPTSECTIONVIEWS", Cat::Sections, "Section View List", Obj::None, "SectionViews"),
    old("RD_PADVOLUME", Cat::Sections, "Grading Volumes"),
    old("RD_FEATVOLUME", Cat::Sections, "Feature Line Grading Volumes"),
    old("RD_FEATLIST", Cat::Sections, "Feature Line Elevations"),
    old("RD_SURFSTATS", Cat::Surfaces, "Surface Statistics"),
    d("RD_RPTELEVBANDS", Cat::Surfaces, "Elevation Bands (areas)", Obj::Surface, "ElevationBands"),
    d("RD_RPTSLOPEBANDS", Cat::Surfaces, "Slope Bands (areas)", Obj::Surface, "SlopeBands"),
    d("RD_RPTSURFVOLUMES", Cat::Surfaces, "Volume Surfaces Summary", Obj::None, "SurfaceVolumes"),
    d("RD_RPTSURFPOINTS", Cat::Surfaces, "Surface Points", Obj::Surface, "SurfacePoints"),
    d("RD_RPTPOINTLIST", Cat::Points, "Point List", Obj::Points, "PointList"),
    d("RD_RPTPOINTINVERSE", Cat::Points, "Point Inverse", Obj::Points, "PointInverse"),
    d("RD_RPTDESCKEYS", Cat::Points, "Description Key Summary", Obj::Points, "DescKeys"),
    d("RD_RPTRIVERPROFILE", Cat::Hydraulics, "River Profile Output Table", Obj::River, "RiverProfile"),
    d("RD_RPTRIVERXS", Cat::Hydraulics, "River Cross Section Table", Obj::River, "RiverXS"),
    d("RD_RPTRIVERSTRUCT", Cat::Hydraulics, "River Structure Table", Obj::River, "RiverStructures"),
    d("RD_RPTPIPES", Cat::PipeNetworks, "Pipe Table", Obj::PipeNet, "Pipes"),
    d("RD_RPTSTRUCTURES", Cat::PipeNetworks, "Structure Table", Obj::PipeNet, "Structures"),
    d("RD_RPTPIPEVIOLATIONS", Cat::PipeNetworks, "Pipe Network Violations", Obj::PipeNet, "PipeViolations"),
    d("RD_RPTSTORMSEWER", Cat::PipeNetworks, "Storm Sewer Design", Obj::PipeNet, "StormSewer"),
    d("RD_RPTSANITARY", Cat::PipeNetworks, "Sanitary Sewer Design", Obj::PipeNet, "SanitarySewer"),
    d("RD_RPTPIPEQTY", Cat::PipeNetworks, "Pipe Network Quantities (materials and sizes)", Obj::PipeNet, "PipeQuantities"),
    d("RD_RPTCONFLICTS", Cat::PipeNetworks, "Utility Conflicts (interference check)", Obj::None, "Conflicts"),
    d("RD_RPTUTILCROSS", Cat::PipeNetworks, "Utility Crossings (every crossing, OK or not)", Obj::None, "UtilityCrossings"),
    old("RD_PARCELREPORT", Cat::Parcels, "Parcel Reports (area, map check, legal description)"),
    old("RD_TRAVREPORT", Cat::Survey, "Traverse Reports (observations, courses, adjustment, stations)"),
    d("RD_RPTINVENTORY", Cat::Project, "Project Inventory", Obj::None, "Inventory"),
    d("RD_RPTDATAREFS", Cat::Project, "Data References", Obj::None, "DataRefs"),
    d("RD_RPTSHEETS", Cat::Project, "Sheets List", Obj::None, "Sheets"),
];

pub(crate) fn def_of(cmd: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.cmd.eq_ignore_ascii_case(cmd))
}

fn of_cat(cat: Cat) -> Vec<&'static Def> {
    DEFS.iter().filter(|d| d.cat == cat).collect()
}

// ── Typed options ───────────────────────────────────────────────────────

/// A report command's typed options.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct RptArgs {
    /// The object's name (the words that are not options).
    pub(super) name: String,
    pub(super) with: Option<String>,
    pub(super) align: Option<String>,
    pub(super) group: Option<String>,
    pub(super) surf: Option<String>,
    pub(super) range: Range,
    pub(super) ranges: Option<usize>,
    pub(super) breaks: Option<Vec<f64>>,
    pub(super) out: Option<Output>,
    pub(super) table: bool,
    /// The table's upper-left corner, drawing x, y.
    pub(super) at: Option<[f64; 2]>,
}

const KEYS: &str = "WITH=, ALIGN=, GROUP=, SURF=, FROM=, TO=, STEP=, RANGES=, BREAKS=, OUT=, TABLE=, AT=";

pub(super) fn rpt_args(args: &str) -> Result<RptArgs, String> {
    let (opts, hex, name) = split_args(args);
    if let Some(h) = hex {
        return Err(format!("#{h}: name the object; reports don't take a pick"));
    }
    let mut a = RptArgs { name, ..Default::default() };
    let number = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    for (k, v) in opts {
        match k.as_str() {
            "WITH" => a.with = Some(v),
            "ALIGN" => a.align = Some(v),
            "GROUP" => a.group = Some(v),
            "SURF" => a.surf = Some(v),
            "FROM" => a.range.from = Some(parse_station(&v)?),
            "TO" => a.range.to = Some(parse_station(&v)?),
            "STEP" => a.range.step = Some(number("STEP", &v).and_then(|s| if s > 0.0 { Ok(s) } else { Err(format!("STEP={v}: above 0")) })?),
            "RANGES" => a.ranges = Some(v.parse::<usize>().ok().filter(|n| (1..=64).contains(n)).ok_or_else(|| format!("RANGES={v}: a whole number from 1 to 64"))?),
            "BREAKS" => {
                let b = v.split(',').map(|x| number("BREAKS", x.trim())).collect::<Result<Vec<f64>, String>>()?;
                civil_engine::surface::check_breaks(&b).map_err(|e| format!("BREAKS={v}: {e}"))?;
                a.breaks = Some(b);
            }
            "OUT" => a.out = Some(Output::parse(&v)?),
            "TABLE" => {
                a.table = match v.to_ascii_lowercase().as_str() {
                    "yes" | "on" | "1" | "true" => true,
                    "no" | "off" | "0" | "false" => false,
                    _ => return Err(format!("TABLE={v}: yes or no")),
                }
            }
            "AT" => {
                let (x, y) = v.split_once([',', ':']).ok_or_else(|| format!("AT={v}: write x:y"))?;
                a.at = Some([number("AT", x.trim())?, number("AT", y.trim())?]);
            }
            _ => return Err(format!("Unknown option '{k}' ({KEYS})")),
        }
    }
    if let (Some(f), Some(t)) = (a.range.from, a.range.to) {
        if t < f {
            return Err(format!("TO={t} is before FROM={f}"));
        }
    }
    Ok(a)
}

// ── Building ────────────────────────────────────────────────────────────

/// A built report and the file stem it is written under.
pub(super) struct Built {
    pub(super) report: Report,
    pub(super) stem: String,
}

fn alignment_named(p: &Project, name: &str) -> Result<(String, Alignment), String> {
    let data = if name.trim().is_empty() {
        let all = p.alignments();
        match all.len() {
            1 => all.into_iter().next().expect("one"),
            0 => return Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            _ => return Err(format!("Name the alignment: {}", all.iter().filter_map(|d| d.name.clone()).collect::<Vec<_>>().join(", "))),
        }
    } else {
        p.alignment(name)?
    };
    let n = data.name.clone().unwrap_or_else(|| name.to_owned());
    let a = Alignment::new(&data).map_err(|e| format!("{n}: {e}"))?;
    Ok((n, a))
}

fn corridor_named(p: &Project, name: &str) -> Result<CorridorData, String> {
    let mut all = p.corridors();
    if all.is_empty() {
        return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name));
    }
    if name.trim().is_empty() {
        if all.len() == 1 {
            return Ok(all.remove(0));
        }
        return Err(format!("Name the corridor: {}", all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")));
    }
    let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
    let i = find_named(&names, name).ok_or_else(|| format!("No corridor '{}' ({})", name.replace('_', " "), names.join(", ")))?;
    Ok(all.swap_remove(i))
}

/// The points of `group` (all when none), refusing an empty selection.
fn chosen_points<'a>(store: &'a civil_engine::points::PointStore, group: Option<&str>) -> Result<Vec<&'a civil_engine::points::CogoPoint>, String> {
    let pts = store.select(group).map_err(|e| e.to_string())?;
    if store.points.is_empty() {
        return Err("The project has no points. Import some with RD_POINTIMPORT.".into());
    }
    Ok(pts)
}

/// The group a points report is about: the name typed bare, else GROUP=.
fn point_group(a: &RptArgs) -> Option<String> {
    let g = if a.name.trim().is_empty() { a.group.clone() } else { Some(a.name.trim().to_owned()) };
    g.filter(|g| !g.is_empty() && g != "*")
}

/// A typed group name as the group is stored.
fn stored_group(store: &civil_engine::points::PointStore, g: Option<String>) -> Option<String> {
    g.map(|g| store.group(&g).map_or(g, |x| x.name.clone()))
}

/// Build report `def` from the project with the typed options, or why
/// not. Nothing is written here.
pub(super) fn build(p: &Project, def: &Def, a: &RptArgs) -> Result<Built, String> {
    let stem = |object: &str| format!("{object}_{}", def.suffix);
    let built = |report: Report, stem: String| Ok(Built { report, stem });
    match def.cmd {
        "RD_RPTSTAEQ" | "RD_RPTSPEEDS" | "RD_RPTCURVES" | "RD_RPTSUPER" | "RD_RPTCROSSINGS" | "RD_RPTPOINTSTAOFF" => {
            let (n, al) = alignment_named(p, &a.name)?;
            let m = rptout::meta(p, Some(&n));
            let r = match def.cmd {
                "RD_RPTSTAEQ" => src::station_equations(&m, &al),
                "RD_RPTSPEEDS" => src::design_speeds(&m, &al),
                "RD_RPTCURVES" => src::curves_only(&m, &al),
                "RD_RPTSUPER" => {
                    let f = p.load_super_file(&n).ok_or_else(|| format!("'{n}' has no superelevation. Calculate it with RD_SUPERELEV."))?;
                    let (curves, warnings) = civil_engine::superelevation::calculate_file(&al, &f);
                    let mut r = src::super_stations(&m, &al, &f.settings, &curves);
                    for w in warnings {
                        r.note(w);
                    }
                    r
                }
                "RD_RPTCROSSINGS" => {
                    let others: Vec<Alignment> = match &a.with {
                        Some(w) => vec![alignment_named(p, w)?.1],
                        None => p.alignments().iter().filter(|d| d.name.as_deref() != Some(n.as_str())).filter_map(|d| Alignment::new(d).ok()).collect(),
                    };
                    src::crossings(&m, &al, &others.iter().collect::<Vec<_>>())
                }
                _ => {
                    a.range.check_on(&al, &m.stations)?;
                    let store = p.points()?;
                    let g = a.group.clone().filter(|g| !g.is_empty() && g != "*");
                    let pts = chosen_points(&store, g.as_deref())?;
                    let g = stored_group(&store, g);
                    let mut r = src::point_station_offsets(&m, &al, &pts, &a.range);
                    r.header.insert(2, ("Points".into(), g.unwrap_or_else(|| "all points".into())));
                    r
                }
            };
            built(r, stem(&n))
        }
        "RD_RPTGRADEBREAKS" | "RD_RPTPROFDIFF" => {
            let pr = super::profile::find_profile(p, &a.name, a.align.as_deref())?;
            let (n, al) = alignment_named(p, &pr.alignment)?;
            let m = rptout::meta(p, Some(&n));
            if def.cmd == "RD_RPTGRADEBREAKS" {
                return built(src::grade_breaks(&m, &al, &pr.name, &pr.pvis)?, format!("{n}_{}_{}", pr.name, def.suffix));
            }
            a.range.check_on(&al, &m.stations)?;
            let w = a.with.as_deref().ok_or("Name the profile to subtract with WITH= (for example FG WITH=EG)")?;
            let other = super::profile::find_profile(p, w, Some(&n))?;
            let (pa, pb) = (pr.profile().map_err(|e| e.to_string())?, other.profile().map_err(|e| e.to_string())?);
            built(src::profile_difference(&m, &al, (&pr.name, &other.name), &pa, &pb, &a.range), format!("{n}_{}_{}_{}", pr.name, other.name, def.suffix))
        }
        "RD_RPTSLOPESTAKE" | "RD_RPTPOINTCODES" | "RD_RPTREGIONS" | "RD_RPTSHAPEAREAS" | "RD_RPTLINKS" | "RD_RPTCORRSUMMARY" => {
            let c = corridor_named(p, &a.name)?;
            let (n, al) = alignment_named(p, &c.alignment)?;
            let m = rptout::meta(p, Some(&n));
            if def.cmd == "RD_RPTREGIONS" {
                return built(src::regions(&m, &al, &c), stem(&c.name));
            }
            if def.cmd != "RD_RPTCORRSUMMARY" {
                a.range.check_on(&al, &m.stations)?;
            }
            let sections = super::corridor::corridor_sections(p, &c)?;
            let r = match def.cmd {
                "RD_RPTSLOPESTAKE" => {
                    let s = a.surf.clone().or_else(|| c.surface.clone()).ok_or_else(|| format!("Corridor '{}' has no target surface; name one with SURF=", c.name))?;
                    let sd = p.surface(&s)?;
                    let idx = civil_engine::surface::TinIndex::new(&sd.tin);
                    src::slope_stakes(&m, &al, &c.name, &sd.name, &sections, &|pt| idx.elevation_at(pt), &a.range)
                }
                "RD_RPTPOINTCODES" => src::point_codes(&m, &al, &c.name, &sections, &a.range),
                "RD_RPTSHAPEAREAS" => src::shape_areas(&m, &al, &c.name, &sections, &a.range),
                "RD_RPTLINKS" => src::links(&m, &al, &c.name, &sections, &a.range),
                _ => corridor_summary(&m, p, &al, &c, &sections),
            };
            built(r, stem(&c.name))
        }
        "RD_RPTCURBRETURNS" => built(curb_returns(&rptout::meta(p, None), p), format!("{}_{}", p.name, def.suffix)),
        "RD_RPTMASSHAUL" => {
            let views = p.mass_hauls();
            let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
            let i = if a.name.trim().is_empty() {
                match views.len() {
                    1 => 0,
                    0 => return Err("No mass haul views yet. Make one with RD_MASSHAUL.".into()),
                    _ => return Err(format!("Name the mass haul view: {}", names.join(", "))),
                }
            } else {
                find_named(&names, &a.name).ok_or_else(|| format!("No mass haul view '{}' ({})", a.name.replace('_', " "), names.join(", ")))?
            };
            let v = &views[i];
            let (al, _, mh, _) = super::mass_haul::build(p, v)?;
            let m = rptout::meta(p, Some(&v.alignment));
            built(src::mass_haul_reaches(&m, &al, &v.name, &mh), stem(&v.name))
        }
        "RD_RPTSECTIONVIEWS" => built(section_view_list(&rptout::meta(p, None), p), format!("{}_{}", p.name, def.suffix)),
        "RD_RPTELEVBANDS" | "RD_RPTSLOPEBANDS" | "RD_RPTSURFPOINTS" => {
            let s = if a.name.trim().is_empty() {
                let all = p.surfaces();
                match all.len() {
                    1 => all.into_iter().next().expect("one"),
                    0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                    _ => return Err(format!("Name the surface: {}", all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
                }
            } else {
                p.surface(&a.name)?
            };
            let m = rptout::meta(p, None);
            let r = match def.cmd {
                "RD_RPTSURFPOINTS" => src::surface_points(&m, &s.name, &s.tin),
                cmd => src::surface_bands(&m, &s, cmd == "RD_RPTSLOPEBANDS", a.ranges.unwrap_or(5), a.breaks.clone()),
            };
            if s.tin.triangles.is_empty() && def.cmd != "RD_RPTSURFPOINTS" {
                return Err(format!("Surface '{}' has no triangles", s.name));
            }
            built(r, stem(&s.name))
        }
        "RD_RPTSURFVOLUMES" => built(src::volume_summary(&rptout::meta(p, None), &p.surfaces()), format!("{}_{}", p.name, def.suffix)),
        "RD_RPTPOINTLIST" | "RD_RPTPOINTINVERSE" | "RD_RPTDESCKEYS" => {
            let store = p.points()?;
            let g = point_group(a);
            let pts = chosen_points(&store, g.as_deref())?;
            let g = stored_group(&store, g);
            let keys = p.desc_keys();
            let m = rptout::meta(p, None);
            let r = match def.cmd {
                "RD_RPTPOINTLIST" => src::point_list(&m, &store, &keys, &pts, g.as_deref()),
                "RD_RPTPOINTINVERSE" => src::point_inverse(&m, &pts, g.as_deref()),
                _ => {
                    let mut r = src::desc_key_summary(&m, &keys, &pts);
                    r.header.insert(1, ("Points".into(), g.clone().unwrap_or_else(|| "all points".into())));
                    r
                }
            };
            built(r, stem(g.as_deref().unwrap_or(&p.name)))
        }
        "RD_RPTRIVERPROFILE" | "RD_RPTRIVERXS" | "RD_RPTRIVERSTRUCT" => {
            use civil_engine::hydraulics::{river, river_out};
            let name = if a.name.trim().is_empty() {
                let all = river::river_names(&p.dir);
                match all.len() {
                    1 => all.into_iter().next().expect("one"),
                    0 => return Err(format!("Project '{}' has no river models. Make one with RD_RIVER.", p.name)),
                    _ => return Err(format!("Name the river: {}", all.join(", "))),
                }
            } else {
                a.name.trim().to_owned()
            };
            let (real, model) = river::load_river(&p.dir, &name)?;
            let results = river::load_results(&p.dir, &real).ok_or_else(|| format!("River '{real}' has no results yet. Compute it with RD_RIVERRUN {real}."))?;
            let stale = river::out_of_date(&p.core(), &real).unwrap_or(true);
            let m = rptout::meta(p, Some(&model.alignment));
            let r = match def.cmd {
                "RD_RPTRIVERPROFILE" => river_out::profile_table(&m, &real, &model, &results, stale),
                "RD_RPTRIVERSTRUCT" => river_out::structure_table(&m, &real, &model, &results, stale),
                _ => river_out::xs_table(&m, &real, &model, &results, stale),
            };
            built(r, stem(&real))
        }
        "RD_RPTPIPES" | "RD_RPTSTRUCTURES" | "RD_RPTPIPEVIOLATIONS" | "RD_RPTSTORMSEWER" | "RD_RPTSANITARY" | "RD_RPTPIPEQTY" => {
            use civil_engine::hydraulics::{pipe_out, pipenet};
            let name = if a.name.trim().is_empty() {
                let all = pipenet::network_names(&p.dir);
                match all.len() {
                    1 => all.into_iter().next().expect("one"),
                    0 => return Err(format!("Project '{}' has no pipe networks. Make one with RD_PIPENET.", p.name)),
                    _ => return Err(format!("Name the network: {}", all.join(", "))),
                }
            } else {
                a.name.trim().to_owned()
            };
            let (real, net) = pipenet::load_network(&p.dir, &name)?;
            if def.cmd == "RD_RPTPIPEQTY" {
                // From the network itself: computed or not.
                return built(pipe_out::quantity_table(&rptout::meta(p, None), &real, &net), stem(&real));
            }
            let results = pipenet::load_results(&p.dir, &real).ok_or_else(|| format!("Pipe network '{real}' has no results yet. Compute it with RD_PIPERUN {}.", real.replace(' ', "_")))?;
            let stale = pipenet::out_of_date(&p.core(), &real).unwrap_or(true);
            let m = rptout::meta(p, None);
            let r = match def.cmd {
                "RD_RPTPIPES" => pipe_out::pipe_table(&m, &results, stale),
                "RD_RPTSTRUCTURES" => pipe_out::structure_table(&m, &results, stale),
                "RD_RPTSTORMSEWER" => pipe_out::storm_table(&m, &results, stale),
                "RD_RPTSANITARY" => pipe_out::sanitary_table(&m, &results, stale),
                _ => pipe_out::violations_table(&m, &results, stale),
            };
            built(r, stem(&real))
        }
        "RD_RPTCONFLICTS" | "RD_RPTUTILCROSS" => {
            use civil_engine::hydraulics::{interference, interference_out};
            let set = interference::load_conflicts(&p.dir).ok_or_else(|| format!("Project '{}' has no interference check yet. Run RD_CONFLICTS.", p.name))?;
            let stale = interference::out_of_date(&p.core()).unwrap_or(true);
            let al = (!set.options.alignment.is_empty()).then_some(set.options.alignment.as_str());
            let m = rptout::meta(p, al);
            let r = if def.cmd == "RD_RPTCONFLICTS" { interference_out::conflicts_table(&m, &set, stale) } else { interference_out::crossings_table(&m, &set, stale) };
            built(r, format!("{}_{}", p.name, def.suffix))
        }
        "RD_RPTINVENTORY" => built(inventory(&rptout::meta(p, None), p), format!("{}_{}", p.name, def.suffix)),
        "RD_RPTDATAREFS" => built(data_refs(&rptout::meta(p, None), p), format!("{}_{}", p.name, def.suffix)),
        "RD_RPTSHEETS" => built(sheets(&rptout::meta(p, None), p), format!("{}_{}", p.name, def.suffix)),
        other => Err(format!("{other} is not a report")),
    }
}

// ── Reports only the plugin's project can build ─────────────────────────

/// Civil 3D's corridor summary: the baseline, extent, regions,
/// assemblies, target, the sections built, codes, corridor surfaces and
/// the intersections and cul-de-sacs it belongs to.
pub(super) fn corridor_summary(m: &Meta, p: &Project, a: &Alignment, c: &CorridorData, sections: &[CorridorSection]) -> Report {
    let mut r = m.report("Corridor Summary", Some(("Corridor", &c.name))).col("Item", ColKind::Text).col("Value", ColKind::Text);
    let regions = c.effective_regions(a);
    let st = |s: f64| m.stations.format(s);
    let len: f64 = regions.iter().map(|g| a.station_to_internal(g.end) - a.station_to_internal(g.start)).sum();
    let surfaces: Vec<String> = p
        .surfaces()
        .into_iter()
        .filter(|s| matches!(&s.definition, civil_engine::surface::Definition::Corridor { corridor, .. } if corridor.eq_ignore_ascii_case(&c.name)))
        .map(|s| s.name)
        .collect();
    let core = p.core();
    let is = |n: &Option<String>| n.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&c.name));
    let mut joins: Vec<String> = core
        .intersections()
        .into_iter()
        .filter(|x| {
            x.returns.iter().any(|rr| is(&rr.corridor))
                || x.primary_corridor.as_ref().is_some_and(|b| b.corridor.eq_ignore_ascii_case(&c.name))
                || x.secondary_corridor.as_ref().is_some_and(|b| b.corridor.eq_ignore_ascii_case(&c.name))
        })
        .map(|x| format!("{} (intersection)", x.name))
        .collect();
    joins.extend(
        core.culdesacs()
            .into_iter()
            .filter(|x| is(&x.loop_corridor) || x.road_corridor.as_ref().is_some_and(|b| b.corridor.eq_ignore_ascii_case(&c.name)))
            .map(|x| format!("{} (cul-de-sac)", x.name)),
    );
    let codes: Vec<String> = civil_engine::corridor::feature_line_runs(sections).into_iter().map(|(n, _)| n).collect();
    let links = civil_engine::corridor::link_codes(sections);
    let none = |v: &[String]| if v.is_empty() { "none".to_owned() } else { v.join(", ") };
    let rows: Vec<(&str, String)> = vec![
        ("Baseline alignment", c.alignment.clone()),
        ("Profile", c.profile.clone()),
        ("Start station", regions.first().map(|g| st(g.start)).unwrap_or_default()),
        ("End station", regions.last().map(|g| st(g.end)).unwrap_or_default()),
        ("Length (m)", civil_engine::report::fixed(len, 3)),
        ("Regions", regions.len().to_string()),
        ("Assemblies", c.assembly_names().join(", ")),
        ("Frequency (m)", civil_engine::report::fixed(c.frequency, 3)),
        ("Target surface", c.surface.clone().unwrap_or_else(|| "none".into())),
        ("Sections built", sections.len().to_string()),
        ("Point codes", none(&codes)),
        ("Link codes", none(&links)),
        ("Corridor surfaces", none(&surfaces)),
        ("Intersections", none(&joins)),
    ];
    for (k, v) in rows {
        r.row(vec![k.into(), v.into()]);
    }
    r
}

/// Every curb return of the project's intersections (radius, stations on
/// both roads, the ends' coordinates and elevations), then the cul-de-sac
/// loops.
pub(super) fn curb_returns(m: &Meta, p: &Project) -> Report {
    let mut r = m
        .report("Curb Returns", None)
        .col("Return", ColKind::Text)
        .col("Quadrant", ColKind::Text)
        .col("Radius", ColKind::metres())
        .col("Primary Station", ColKind::station())
        .col("Secondary Station", ColKind::station())
        .col("Length", ColKind::metres())
        .col("Start Northing", ColKind::metres())
        .col("Start Easting", ColKind::metres())
        .col("Start Elevation", ColKind::metres())
        .col("End Northing", ColKind::metres())
        .col("End Easting", ColKind::metres())
        .col("End Elevation", ColKind::metres());
    // The return's alignment ends and its profile's elevations there.
    let ends = |alignment: &str, profile: &str| -> Option<(Alignment, Option<f64>, Option<f64>)> {
        let a = Alignment::new(&p.alignment_stored(alignment).ok()?).ok()?;
        let pr = p.profiles(alignment).into_iter().find(|x| x.name.eq_ignore_ascii_case(profile)).and_then(|x| x.profile().ok());
        let (s0, s1) = (a.internal_start(), a.station_to_internal(a.sta_end()));
        let z = |s: f64| pr.as_ref().and_then(|q| q.elevation_at(s));
        let (z0, z1) = (z(s0), z(s1));
        Some((a, z0, z1))
    };
    let core = p.core();
    for x in core.intersections() {
        r.group(format!("Intersection {} ({} × {})", x.name, x.primary, x.secondary));
        for rr in &x.returns {
            let mut row: Vec<Cell> = vec![rr.alignment.clone().into(), format!("{:+} {:+}", rr.quadrant[0], rr.quadrant[1]).into(), x.radius.into(), rr.sta_primary.into(), rr.sta_secondary.into()];
            match ends(&rr.alignment, &rr.profile) {
                Some((a, z0, z1)) => {
                    let (s, e) = (a.start, a.end());
                    row.extend([a.length.into(), s.n.into(), s.e.into(), z0.into(), e.n.into(), e.e.into(), z1.into()]);
                }
                None => row.push("(alignment missing)".into()),
            }
            r.row(row);
        }
    }
    for x in core.culdesacs() {
        r.group(format!("Cul-de-sac {} ({})", x.name, x.alignment));
        let mut row: Vec<Cell> = vec![x.loop_alignment.clone().into(), "loop".into(), x.radius.into(), x.sta_road.into(), Cell::Empty];
        match ends(&x.loop_alignment, &x.loop_profile) {
            Some((a, z0, z1)) => {
                let (s, e) = (a.start, a.end());
                row.extend([a.length.into(), s.n.into(), s.e.into(), z0.into(), e.n.into(), e.e.into(), z1.into()]);
            }
            None => row.push("(alignment missing)".into()),
        }
        r.row(row);
    }
    if r.groups.is_empty() {
        r.note(&name_the_buttons("The project has no intersections or cul-de-sacs (RD_INTERSECTION, RD_CULDESAC)."));
    }
    r
}

/// The section view sets: alignment, group, number of views, layout and
/// what is projected onto them.
pub(super) fn section_view_list(m: &Meta, p: &Project) -> Report {
    let mut r = m
        .report("Section Views", None)
        .col("Alignment", ColKind::Text)
        .col("Sample Line Group", ColKind::Text)
        .col_total("Views", ColKind::Int)
        .col("Columns", ColKind::Int)
        .col("V. Exaggeration", ColKind::num(1, ""))
        .col("Grid H", ColKind::metres())
        .col("Grid V", ColKind::metres())
        .col("Points", ColKind::Int)
        .col("Crossings", ColKind::Int)
        .col("Objects", ColKind::Int);
    for v in p.section_views() {
        let views = p.alignment(&v.alignment).ok().and_then(|d| Alignment::new(&d).ok()).and_then(|a| {
            let g = p.sample_groups(&v.alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&v.group))?;
            g.lines(&a).ok().map(|l| l.len())
        });
        r.row(vec![
            v.alignment.clone().into(),
            v.group.clone().into(),
            views.map_or(Cell::Empty, Cell::from),
            v.columns.into(),
            v.vexag.into(),
            v.hgrid.into(),
            v.vgrid.into(),
            v.points.len().into(),
            v.crossings.len().into(),
            v.objects.len().into(),
        ]);
    }
    if r.is_empty() {
        r.note(&name_the_buttons("The project has no section views (RD_SECTIONVIEWS)."));
    }
    r
}

/// Everything the project holds, with counts and what is out of date.
pub(super) fn inventory(m: &Meta, p: &Project) -> Report {
    let mut r = m.report("Project Inventory", None).col("Kind", ColKind::Text).col("Count", ColKind::Int).col("Status", ColKind::Text);
    let aligns = p.alignments();
    let corridors = p.corridors();
    let views = p.profile_views();
    let core = p.core();
    let refs = core.references();
    let ref_count = |kind: &str| refs.iter().filter(|x| x.kind.as_str().eq_ignore_ascii_case(kind)).count();
    let refs_note = |kind: &str| match ref_count(kind) {
        0 => String::new(),
        n => format!("{}", plural(n, "data reference")),
    };
    let names: Vec<String> = aligns.iter().filter_map(|a| a.name.clone()).collect();
    let profiles: usize = names.iter().map(|n| p.profiles(n).len()).sum();
    r.row(vec!["Alignments".into(), aligns.len().into(), refs_note("alignment").into()]);
    r.row(vec!["Profiles".into(), profiles.into(), refs_note("profile").into()]);
    r.row(vec!["Surfaces".into(), p.surfaces().len().into(), refs_note("surface").into()]);
    r.row(vec!["Corridors".into(), corridors.len().into(), String::new().into()]);
    let stale_x = core.intersections().iter().filter(|x| x.out_of_date.is_some()).count();
    let stale_frames = p.view_frame_groups().iter().filter(|g| g.sheets_out_of_date(p)).count();
    let stale_refs = refs.iter().filter(|x| !matches!(core.ref_status(x), civil_engine::datarefs::RefStatus::Current)).count();
    for (id, rows) in crate::inventory::rows(p, &aligns, &corridors, &views) {
        let (title, count) = match id {
            crate::inventory::POINTS_TABLE => ("Points", p.points().map(|s| s.points.len()).unwrap_or(0)),
            crate::inventory::POINT_GROUPS_TABLE => ("Point groups", rows.len()),
            crate::inventory::DESC_KEYS_TABLE => ("Description keys", rows.len()),
            crate::inventory::FIGURES_TABLE => ("Figures", rows.len()),
            crate::inventory::PROFILE_VIEWS_TABLE => ("Profile views", rows.len()),
            crate::inventory::SUPER_TABLE => ("Superelevation", rows.len()),
            crate::inventory::SAMPLE_LINES_TABLE => ("Sample line groups", rows.len()),
            crate::inventory::SECTION_VIEWS_TABLE => ("Section view sets", rows.len()),
            crate::inventory::VOLUME_TABLES_TABLE => ("Volume tables", rows.len()),
            crate::inventory::MASS_HAULS_TABLE => ("Mass haul views", rows.len()),
            crate::inventory::VIEW_FRAMES_TABLE => ("View frame groups", rows.len()),
            crate::inventory::SHEETS_TABLE => ("Sheets", rows.len()),
            crate::inventory::POLYSECTIONS_TABLE => ("Polyline sections", rows.len()),
            crate::inventory::ASSEMBLIES_TABLE => ("Assemblies", rows.len()),
            crate::inventory::INTERSECTIONS_TABLE => ("Intersections and cul-de-sacs", rows.len()),
            crate::inventory::GRADINGS_TABLE => ("Gradings", rows.len()),
            crate::inventory::DRAINAGE_TABLE => ("Drainage", rows.len()),
            crate::inventory::IMAGERY_TABLE => ("Imagery", rows.len()),
            crate::inventory::TERRAIN_TABLE => ("Terrain downloads", rows.len()),
            crate::inventory::COORDSYS_TABLE => ("Coordinate system", rows.len()),
            crate::inventory::REPORTS_TABLE => ("Report files", rows.len()),
            crate::inventory::DATAREFS_TABLE => ("Data references", rows.len()),
            _ => continue,
        };
        let status = match id {
            crate::inventory::INTERSECTIONS_TABLE if stale_x > 0 => format!("{stale_x} out of date"),
            crate::inventory::VIEW_FRAMES_TABLE if stale_frames > 0 => format!("sheets of {stale_frames} out of date"),
            crate::inventory::DATAREFS_TABLE if stale_refs > 0 => format!("{stale_refs} out of date or broken"),
            _ if rows.first().is_some_and(|r| r.first().is_some_and(|c| c.starts_with("unreadable"))) => "unreadable".into(),
            _ => String::new(),
        };
        r.row(vec![title.into(), count.into(), status.into()]);
    }
    r
}

/// The project's data references and their status.
pub(super) fn data_refs(m: &Meta, p: &Project) -> Report {
    let mut r = m
        .report("Data References", None)
        .col("Kind", ColKind::Text)
        .col("Name Here", ColKind::Text)
        .col("Source Project", ColKind::Text)
        .col("Source Name", ColKind::Text)
        .col("Status", ColKind::Text);
    for row in crate::inventory::dataref_rows(p) {
        r.row(row.into_iter().map(Cell::from).collect());
    }
    if r.is_empty() {
        r.note(&name_the_buttons("The project has no data references (RD_DATAREF)."));
    }
    r
}

/// The sheet layouts RD_SHEETS made, by view frame group.
pub(super) fn sheets(m: &Meta, p: &Project) -> Report {
    let mut r = m.report("Sheets", None).col("Layout", ColKind::Text).col("Profile View", ColKind::Text).col("Alignment", ColKind::Text).col("Scale", ColKind::Text).col("Status", ColKind::Text);
    for g in p.view_frame_groups() {
        let Some(s) = &g.sheets else { continue };
        r.group(format!("View frame group {}", g.name));
        let status = if g.sheets_out_of_date(p) { "out of date" } else { "current" };
        for (i, l) in s.layouts.iter().enumerate() {
            r.row(vec![l.clone().into(), s.profile_views.get(i).cloned().unwrap_or_default().into(), g.alignment.clone().into(), g.scale_text().into(), status.into()]);
        }
    }
    if r.is_empty() {
        r.note(&name_the_buttons("The project has no sheets (RD_SHEETS)."));
    }
    r
}

// ── Running ─────────────────────────────────────────────────────────────

/// `RD_RPT… [object] [options]`: build, write and (TABLE=yes) draw one
/// report. Bare, the dialog on this report.
pub fn rpt(host: &mut dyn HostApi, cmd: &str, args: &str) {
    report(host, |host| {
        let def = def_of(cmd).ok_or_else(|| format!("{cmd} is not a report"))?;
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(ReportsDialog::for_report(&p, def))));
            return Ok(());
        }
        let a = rpt_args(args)?;
        let b = build(&p, def, &a)?;
        if a.table && a.at.is_none() {
            // Refused above before any pick; the pick dispatches once.
            host.start_interactive(crate::commands::polished(Box::new(PickTableCorner { line: format!("{} {}", def.cmd, args.trim()) })));
            return Ok(());
        }
        let w = rptout::write(&p, &b.stem, &b.report, a.out.unwrap_or(Output::Both))?;
        let mut msg = format!("Civil-OCS: {} ({}): {}.", b.report.title, plural(b.report.len(), "row"), w.text());
        // Saved results that are out of date: the HTML page says so in its
        // header, and so does this line (hunt 3: it did not).
        if let Some(status) = b.report.status() {
            msg.push_str(&say_the_buttons(&format!(" Results {status}.")));
        }
        if let Some(at) = a.at.filter(|_| a.table) {
            host.push_undo(&undo_cmd(def.cmd));
            draw::ensure_layers(host);
            let tag = Tag::bare("RPT", &b.stem);
            draw::erase_tagged(host, &[rptout::LAYER_REPORT_TABLE], &tag);
            let n = draw::add_tagged(host, rptout::table_entities(&b.report, at, p.label_set().text_height), &tag);
            host.bump_geometry();
            host.set_dirty();
            msg.push_str(&format!(" Table drawn at {:.3}, {:.3} ({n_entities}).", at[0], at[1], n_entities = plural(n, "entity")));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// TABLE=yes typed with no AT=: the next click dispatches the line with it.
pub(super) struct PickTableCorner {
    pub(super) line: String,
}

impl InteractiveCommand for PickTableCorner {
    fn prompt(&self) -> String {
        format!("{}  Pick the upper-left corner of the table:", self.line.split_whitespace().next().unwrap_or("RD_REPORTS"))
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("{} {}", self.line, at_token(pt)))
    }
}

// ── RD_REPORTS ──────────────────────────────────────────────────────────

/// `RD_REPORTS`: the report picker dialog.
pub fn reports(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err("RD_REPORTS takes no options: it opens the report picker. Each report has its own typed command (RD_RPT…).".into());
        }
        let p = project::current(host)?;
        host.start_interactive(crate::commands::polished(Box::new(ReportsDialog::new(&p))));
        Ok(())
    });
}

/// The project's objects the dialog's lists offer.
#[derive(Debug, Clone, Default)]
pub(super) struct Lists {
    pub(super) aligns: Vec<String>,
    /// (alignment, profile).
    pub(super) profiles: Vec<(String, String)>,
    pub(super) corridors: Vec<String>,
    pub(super) surfaces: Vec<String>,
    pub(super) groups: Vec<String>,
    pub(super) mass: Vec<String>,
    pub(super) rivers: Vec<String>,
    pub(super) pipenets: Vec<String>,
    /// The user's report templates (`reports/templates/`), for My reports.
    pub(super) templates: Vec<String>,
}

impl Lists {
    fn of(p: &Project) -> Self {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let profiles = aligns.iter().flat_map(|a| p.profiles(a).into_iter().map(move |pr| (a.clone(), pr.name))).collect();
        Self {
            templates: civil_engine::report_creator::template_names(&p.dir),
            profiles,
            corridors: p.corridors().into_iter().map(|c| c.name).collect(),
            surfaces: p.surfaces().into_iter().map(|s| s.name).collect(),
            // Hunt 4: without the built-in All Points group, which the lists' own
            // "All points" row already is (two rows read the same but for a capital).
            groups: super::group_pick::names_in(p),
            mass: p.mass_hauls().into_iter().map(|v| v.name).collect(),
            rivers: civil_engine::hydraulics::river::river_names(&p.dir),
            pipenets: civil_engine::hydraulics::pipenet::network_names(&p.dir),
            aligns,
        }
    }
}

/// A name the typed line carries as its object (spaces between words,
/// no `=` or `#`).
fn carried(n: &str) -> Result<String, String> {
    let words = n.split_whitespace().collect::<Vec<_>>().join(" ");
    if words != n || n.contains(['=', '#']) || n.is_empty() {
        return Err(format!("'{n}': the typed line can't carry this name (single spaces between words, no = or #); rename it"));
    }
    Ok(words)
}

/// A name in an option value: spaces as `_`.
fn opt_name(n: &str) -> Result<String, String> {
    Ok(carried(n)?.replace(' ', "_"))
}

/// `RD_REPORTS`, page by page: 1 picks the group, 2 the report, its object
/// and options, the output, and whether to draw it as a table. OK checks the
/// line as the typed form would (building the report, so a refusal reopens
/// the dialog with the reason) and dispatches it once; with a table it
/// first takes the corner here, so the one Dispatch carries `AT=` (a
/// Dispatch into a pick would be cancelled). An older report command is
/// dispatched bare and opens its own dialog.
pub(super) struct ReportsDialog {
    pub(super) page: u8,
    pub(super) cat: usize,
    /// Index in the group's reports.
    pub(super) pick: usize,
    /// Opened from one report's button: that report only, no page 1.
    fixed: Option<&'static str>,
    pub(super) obj: usize,
    pub(super) with: usize,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) step: String,
    /// Elevation and slope bands: the number of ranges, and the break values.
    pub(super) ranges: String,
    pub(super) breaks: String,
    pub(super) out: usize,
    pub(super) table: bool,
    pub(super) lists: Lists,
    /// For the full check on OK (`None` in tests: the line only).
    project: Option<Project>,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
    /// After OK with a table: the line, waiting for the corner.
    pub(super) corner: Option<String>,
    /// My reports: the chosen template.
    pub(super) template: usize,
}

/// Page 1's index of My reports: after the groups.
pub(super) const MINE: usize = Cat::ALL.len();

impl ReportsDialog {
    pub(super) fn with_lists(lists: Lists, project: Option<Project>) -> Self {
        Self {
            page: 1,
            cat: 0,
            pick: 0,
            fixed: None,
            obj: 0,
            with: 0,
            from: String::new(),
            to: String::new(),
            step: String::new(),
            ranges: String::new(),
            breaks: String::new(),
            out: 0,
            table: false,
            lists,
            project,
            error: None,
            closed: false,
            corner: None,
            template: 0,
        }
    }

    fn new(p: &Project) -> Self {
        Self::with_lists(Lists::of(p), Some(p.clone()))
    }

    /// Opened on My reports (bare `RD_REPORTRUN`).
    pub(super) fn mine(p: &Project) -> Self {
        let mut d = Self::new(p);
        d.cat = MINE;
        d.page = 2;
        d
    }

    /// Whether the dialog is on My reports, the user's templates.
    fn is_mine(&self) -> bool {
        self.fixed.is_none() && self.cat == MINE
    }

    /// My reports' page: the template, what to write, the table tick.
    fn mine_dialog(&self, mut d: DialogDef) -> DialogDef {
        let t = &self.lists.templates;
        d = d.with_control(DialogControl::InfoText {
            text: format!("Page 2 of 2: My reports, your own templates. Make and edit them with {}.", super::common::ribbon_path("RD_REPORTCREATE")),
            align_h: None,
        });
        let options = if t.is_empty() { vec!["(none yet)".to_owned()] } else { t.clone() };
        d.with_control(DialogControl::Choice { id: "template".into(), label: "Template:".into(), options, default_index: self.template.min(t.len().saturating_sub(1)) })
            .with_control(DialogControl::Choice { id: "out".into(), label: "Write:".into(), options: Output::ALL.iter().map(|o| o.label().to_owned()).collect(), default_index: self.out })
            .with_control(DialogControl::Checkbox { id: "table".into(), label: "Also draw it as a table (pick its corner after OK)".into(), default: self.table })
            .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to page 1 instead".into(), default: false })
            .submit_label("Report")
    }

    /// My reports' line: `RD_REPORTRUN <template> [CSV|HTML]`, checked by
    /// running it.
    fn mine_line(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("template") {
            self.template = *index;
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("out") {
            self.out = (*index).min(Output::ALL.len() - 1);
        }
        if let Some(DialogValue::Bool(b)) = values.get("table") {
            self.table = *b;
        }
        let name = self.lists.templates.get(self.template).ok_or_else(|| format!("the project has no report templates yet. Make one with {}", super::common::ribbon_path("RD_REPORTCREATE")))?;
        let mut line = format!("RD_REPORTRUN {}", carried(name)?);
        let out = Output::ALL[self.out];
        if out != Output::Both {
            line.push_str(&format!(" {}", out.token().to_ascii_uppercase()));
        }
        if let Some(p) = &self.project {
            super::rpt_creator::build_saved(p, name)?;
        }
        Ok(line)
    }

    fn for_report(p: &Project, def: &'static Def) -> Self {
        let mut d = Self::new(p);
        d.fix(def);
        d
    }

    pub(super) fn fix(&mut self, def: &'static Def) {
        self.fixed = Some(def.cmd);
        self.page = 2;
        self.cat = Cat::ALL.iter().position(|c| *c == def.cat).unwrap_or(0);
        self.pick = 0;
    }

    fn cat(&self) -> Cat {
        Cat::ALL[self.cat.min(Cat::ALL.len() - 1)]
    }

    /// The reports page 2 offers.
    fn reports(&self) -> Vec<&'static Def> {
        match self.fixed {
            Some(cmd) => def_of(cmd).into_iter().collect(),
            None => of_cat(self.cat()),
        }
    }

    fn def(&self) -> &'static Def {
        let list = self.reports();
        list[self.pick.min(list.len() - 1)]
    }

    /// The object list: (label, the object's line part).
    fn objects(&self) -> Vec<String> {
        let l = &self.lists;
        match self.cat().object() {
            Obj::Alignment => l.aligns.clone(),
            Obj::Profile => l.profiles.iter().map(|(a, p)| format!("{a} / {p}")).collect(),
            Obj::Corridor => l.corridors.clone(),
            Obj::MassHaul => l.mass.clone(),
            Obj::River => l.rivers.clone(),
            Obj::PipeNet => l.pipenets.clone(),
            Obj::Surface => l.surfaces.clone(),
            Obj::Points => std::iter::once("All points".to_owned()).chain(l.groups.iter().cloned()).collect(),
            Obj::None => Vec::new(),
        }
    }

    /// The second list, when the group has one.
    fn seconds(&self) -> Option<(&'static str, Vec<String>)> {
        let l = &self.lists;
        match self.cat() {
            Cat::Alignments => Some((
                "Crossing alignment or point group:",
                std::iter::once("(all alignments / all points)".to_owned()).chain(l.aligns.iter().cloned()).chain(l.groups.iter().map(|g| format!("Group: {g}"))).collect(),
            )),
            Cat::Profiles => Some(("Minus profile (Profile Difference):", std::iter::once("(none)".to_owned()).chain(l.profiles.iter().map(|(a, p)| format!("{a} / {p}"))).collect())),
            Cat::Sections => Some(("Mass haul view (Mass Haul Table):", if l.mass.is_empty() { vec!["(none in this project)".to_owned()] } else { l.mass.clone() })),
            Cat::Corridors => Some(("Target surface (Slope Stake):", std::iter::once("(the corridor's target)".to_owned()).chain(l.surfaces.iter().cloned()).collect())),
            _ => None,
        }
    }

    fn dialog(&self) -> DialogDef {
        // From one report's button the dialog is that report's (B18).
        let title = self.fixed.and_then(def_of).map_or_else(|| "All Reports".to_owned(), Def::title);
        let mut d = DialogDef::new(&title).width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        if self.page == 1 {
            let mut options: Vec<String> = Cat::ALL.iter().map(|c| format!("{} ({} reports)", c.label(), of_cat(*c).len())).collect();
            options.push(format!("My reports ({} templates)", self.lists.templates.len()));
            return d
                .with_control(DialogControl::InfoText {
                    text: "Page 1 of 2. Pick what to report on; the next page lists its reports. Every report writes CSV and a printable HTML page to reports/ in the project, and can be drawn as a table.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::Choice { id: "cat".into(), label: "Reports on:".into(), options, default_index: self.cat })
                .submit_label("Next");
        }
        if self.is_mine() {
            return self.mine_dialog(d);
        }
        let reports = self.reports();
        let fixed = self.fixed.is_some();
        let head = match fixed {
            true => "Writes CSV and a printable HTML page to reports/ in the project.".to_owned(),
            false => format!("Page 2 of 2: {} reports. Reports marked … are the older commands: they take only the object.", self.cat().label()),
        };
        d = d.with_control(DialogControl::InfoText { text: head, align_h: None });
        if !fixed {
            let labels = reports.iter().map(|r| if r.new { r.label.to_owned() } else { format!("{} …", r.label) }).collect();
            d = d.with_control(DialogControl::Choice { id: "report".into(), label: "Report:".into(), options: labels, default_index: self.pick.min(reports.len() - 1) });
        }
        // A field shows when the report reads it: the one report of its
        // own button, or any report of the page.
        let reads = |f: fn(&Def) -> bool| if fixed { f(self.def()) } else { reports.iter().any(|r| f(r)) };
        let kind = match (fixed, self.def().obj) {
            (true, Obj::None | Obj::MassHaul) => Obj::None,
            _ => self.cat().object(),
        };
        if kind != Obj::None {
            let objects = self.objects();
            let options = if objects.is_empty() { vec!["(none in this project)".to_owned()] } else { objects };
            d = d.with_control(DialogControl::Choice { id: "object".into(), label: kind.label().into(), options, default_index: self.obj });
        }
        if let Some((label, options, index)) = self.second_shown() {
            d = d.with_control(DialogControl::Choice { id: "with".into(), label, options, default_index: index });
        }
        if reads(Def::stations) {
            d = d
                .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start):".into(), default: self.from.clone() })
                .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end):".into(), default: self.to.clone() });
        }
        if reads(Def::interval) {
            d = d.with_control(DialogControl::Text { id: "step".into(), label: "Station interval (m; blank: 20):".into(), default: self.step.clone() });
        }
        d = d
            .with_control(DialogControl::Choice { id: "out".into(), label: "Write:".into(), options: Output::ALL.iter().map(|o| o.label().to_owned()).collect(), default_index: self.out })
            .with_control(DialogControl::Checkbox { id: "table".into(), label: "Also draw it as a table (pick its corner after OK)".into(), default: self.table });
        if reads(Def::bands) {
            // Open when a value is there, so a refused one is not hidden.
            let shown = !self.ranges.is_empty() || !self.breaks.is_empty();
            d = d.with_control(super::dialog_rules::options_group_shown(
                vec![
                    DialogControl::Text { id: "ranges".into(), label: "Ranges (blank: 5):".into(), default: self.ranges.clone() },
                    DialogControl::Text { id: "breaks".into(), label: "Or split at:".into(), default: self.breaks.clone() },
                ],
                shown,
            ));
        }
        if !fixed {
            d = d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to page 1 instead".into(), default: false });
        }
        d.submit_label("Report")
    }

    /// Profile Difference's own dialog: the profiles its Minus list
    /// offers, the others of the chosen profile's alignment, by their
    /// place in the project's profiles.
    fn diff_rows(&self) -> Vec<usize> {
        let l = &self.lists;
        let Some((a, _)) = l.profiles.get(self.obj) else { return Vec::new() };
        (0..l.profiles.len()).filter(|i| *i != self.obj && l.profiles[*i].0.eq_ignore_ascii_case(a)).collect()
    }

    /// The second list as the dialog shows it: its label, its rows and the
    /// chosen one. From one report's button it is there only when that
    /// report reads it, with only the rows that report can take.
    fn second_shown(&self) -> Option<(String, Vec<String>, usize)> {
        let (label, options) = self.seconds()?;
        let l = &self.lists;
        let Some(cmd) = self.fixed else { return Some((label.to_owned(), options, self.with)) };
        match cmd {
            "RD_RPTCROSSINGS" => Some(("Crossing alignment:".into(), std::iter::once("(all alignments)".to_owned()).chain(l.aligns.iter().cloned()).collect(), self.with.min(l.aligns.len()))),
            "RD_RPTPOINTSTAOFF" => Some(("Points:".into(), std::iter::once("(all points)".to_owned()).chain(l.groups.iter().cloned()).collect(), self.with.saturating_sub(l.aligns.len()))),
            // Hunt 4 (F): the other profiles of the first one's alignment.
            "RD_RPTPROFDIFF" => {
                let rows = self.diff_rows();
                let options = std::iter::once("(none)".to_owned()).chain(rows.iter().map(|i| l.profiles[*i].1.clone())).collect();
                Some(("Minus profile:".into(), options, super::dialog_rules::narrowed_index(&rows, self.with)))
            }
            "RD_RPTSLOPESTAKE" => Some(("Target surface:".into(), options, self.with)),
            "RD_RPTMASSHAUL" => Some(("Mass haul view:".into(), options, self.with)),
            _ => None,
        }
    }

    /// The fully typed line of an older report command, so OK never
    /// dispatches into a command that opens its own dialog or starts a pick.
    fn older_line(&self, def: &'static Def) -> Result<String, String> {
        let l = &self.lists;
        let arg = match def.cmd {
            "RD_ALIGNREPORT" | "RD_STAKEOUT" | "RD_SECTIONREPORT" | "RD_VOLUMES" | "RD_QUANTITIES" => carried(l.aligns.get(self.obj).ok_or("the project has no alignments")?)?,
            "RD_PROFREPORT" | "RD_SIGHTDIST" => {
                let (a, pr) = l.profiles.get(self.obj).ok_or("the project has no profiles")?;
                format!("{} ALIGN={}", carried(pr)?, opt_name(a)?)
            }
            "RD_SURFSTATS" => carried(l.surfaces.get(self.obj).ok_or("the project has no surfaces")?)?,
            _ => "*".to_owned(),
        };
        Ok(format!("{} {arg}", def.cmd))
    }

    /// Keep page 2's values, then the line OK dispatches, or why not.
    pub(super) fn line(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // A refusal names the dialog's field, not the line's key.
        self.line_keyed(values).map_err(|e| {
            let with = match self.def().cmd {
                "RD_RPTCROSSINGS" => "Crossing alignment",
                _ => "Minus profile",
            };
            super::common::plain_refusal(
                &e,
                &[("WITH", with), ("ALIGN", "Alignment"), ("GROUP", "Point group"), ("SURF", "Target surface"), ("FROM", "From station"), ("TO", "To station"), ("STEP", "Station interval"), ("RANGES", "Ranges"), ("BREAKS", "Split at")],
            )
        })
    }

    /// [`Self::line`], with its refusals still in the line's keys.
    fn line_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |k: &str| match values.get(k) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        let text = |k: &str| match values.get(k) {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        if let Some(i) = choice("report") {
            self.pick = i.min(self.reports().len() - 1);
        }
        // Profile Difference's Minus list as shown: the rows of the
        // profile before this answer.
        let diff = self.fixed == Some("RD_RPTPROFDIFF");
        let rows = if diff { self.diff_rows() } else { Vec::new() };
        if let Some(i) = choice("object") {
            self.obj = i;
        }
        if let Some(i) = choice("with") {
            // The station/offset report's own list holds the point groups
            // only (`second_shown`); the stored row counts the alignments.
            self.with = match self.fixed {
                Some("RD_RPTPOINTSTAOFF") if i > 0 => i + self.lists.aligns.len(),
                Some("RD_RPTPROFDIFF") => super::dialog_rules::narrowed_read(&rows, i),
                _ => i,
            };
        }
        // Another profile chosen: a Minus profile that is not one of its
        // alignment's others goes back to (none).
        if diff && !self.diff_rows().contains(&self.with.wrapping_sub(1)) {
            self.with = 0;
        }
        for (k, slot) in [("from", &mut self.from), ("to", &mut self.to), ("step", &mut self.step), ("ranges", &mut self.ranges), ("breaks", &mut self.breaks)] {
            if let Some(t) = text(k) {
                *slot = t;
            }
        }
        if let Some(i) = choice("out") {
            self.out = i.min(Output::ALL.len() - 1);
        }
        if let Some(DialogValue::Bool(b)) = values.get("table") {
            self.table = *b;
        }
        let def = self.def();
        if !def.new {
            return self.older_line(def);
        }
        let mut words: Vec<String> = vec![def.cmd.to_owned()];
        let objects = self.objects();
        let object = objects.get(self.obj).cloned();
        let l = &self.lists;
        match def.obj {
            // `*`: a bare line would open this dialog again.
            Obj::None => words.push("*".to_owned()),
            Obj::Points => {
                if self.obj > 0 {
                    let g = l.groups.get(self.obj - 1).ok_or("pick a point group")?;
                    words.push(format!("GROUP={}", opt_name(g)?));
                } else {
                    words.push("*".to_owned());
                }
            }
            Obj::Profile => {
                let (a, pr) = l.profiles.get(self.obj).ok_or("the project has no profiles")?;
                words.push(carried(pr)?);
                words.push(format!("ALIGN={}", opt_name(a)?));
            }
            Obj::MassHaul => {
                let v = l.mass.get(self.with).ok_or("the project has no mass haul views (RD_MASSHAUL makes one)")?;
                words.push(carried(v)?);
            }
            _ => words.push(carried(&object.ok_or_else(|| format!("the project has nothing to report on for {}", def.label))?)?),
        }
        if self.with > 0 && def.obj != Obj::MassHaul {
            match def.cmd {
                "RD_RPTCROSSINGS" => {
                    let a = l.aligns.get(self.with - 1).ok_or("pick an alignment to cross with, not a point group")?;
                    words.push(format!("WITH={}", opt_name(a)?));
                }
                "RD_RPTPOINTSTAOFF" => {
                    let g = self.with.checked_sub(1 + l.aligns.len()).and_then(|i| l.groups.get(i)).ok_or("pick a point group for the station/offset report, not an alignment")?;
                    words.push(format!("GROUP={}", opt_name(g)?));
                }
                "RD_RPTPROFDIFF" => {
                    let (a, pr) = &l.profiles[self.with - 1];
                    let (own, _) = &l.profiles[self.obj.min(l.profiles.len().saturating_sub(1))];
                    if !a.eq_ignore_ascii_case(own) {
                        return Err(format!("the two profiles must be on the same alignment ('{own}', not '{a}')"));
                    }
                    words.push(format!("WITH={}", opt_name(pr)?));
                }
                "RD_RPTSLOPESTAKE" => words.push(format!("SURF={}", opt_name(&l.surfaces[self.with - 1])?)),
                _ => {}
            }
        } else if def.cmd == "RD_RPTPROFDIFF" {
            return Err("pick the profile to subtract (Minus profile)".into());
        }
        for (k, v) in [("FROM", &self.from), ("TO", &self.to), ("STEP", &self.step)] {
            if !v.is_empty() {
                if v.split_whitespace().count() > 1 {
                    return Err(format!("{k}='{v}': one value"));
                }
                words.push(format!("{k}={v}"));
            }
        }
        let out = Output::ALL[self.out];
        if out != Output::Both {
            words.push(format!("OUT={}", out.token()));
        }
        if def.bands() {
            if self.ranges.split_whitespace().count() > 1 {
                return Err(format!("Ranges '{}': one whole number", self.ranges));
            }
            if !self.ranges.is_empty() {
                words.push(format!("RANGES={}", self.ranges));
            }
            if !self.breaks.is_empty() {
                words.push(format!("BREAKS={}", self.breaks.split_whitespace().collect::<String>()));
            }
        }
        let line = words.join(" ");
        // The typed form's own checks, on the line OK would dispatch.
        let read = rpt_args(line.strip_prefix(def.cmd).unwrap_or(""))?;
        if let Some(p) = &self.project {
            build(p, def, &read)?;
        }
        Ok(line)
    }
}

impl InteractiveCommand for ReportsDialog {
    /// Hunt 4 (F): Profile Difference's Minus list follows the profile
    /// chosen, in the open dialog.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || self.corner.is_some() || self.page != 2 || self.fixed != Some("RD_RPTPROFDIFF") || !super::dialog_rules::is_list_change(&event, &["object"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.line(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match (&self.corner, &self.error) {
            (Some(_), _) => "RD_REPORTS  Pick the upper-left corner of the table, Enter for no table:".into(),
            (None, Some(e)) => format!("RD_REPORTS  {e}. Fix the values:"),
            (None, None) => "RD_REPORTS  Reports:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.corner.take() {
            Some(line) => CommandStep::Dispatch(format!("{line} TABLE=yes {}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the table's corner mark follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.corner.is_none() {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, true)
    }
    /// An Enter while the dialog is open keeps it; at the corner it writes
    /// the report with no table.
    fn on_enter(&mut self) -> CommandStep {
        if let Some(line) = self.corner.take() {
            return CommandStep::Dispatch(line);
        }
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        if self.page == 1 {
            if let Some(DialogValue::Choice { index, .. }) = values.get("cat") {
                if *index != self.cat {
                    self.pick = 0;
                    self.obj = 0;
                    self.with = 0;
                }
                self.cat = (*index).min(MINE);
            }
            self.page = 2;
            self.error = None;
            return CommandStep::NeedPoint;
        }
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.page = 1;
            self.error = None;
            return CommandStep::NeedPoint;
        }
        let line = if self.is_mine() { self.mine_line(&values) } else { self.line(&values) };
        match line {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                if self.table && (self.is_mine() || self.def().new) {
                    self.corner = Some(line);
                    return CommandStep::NeedPoint;
                }
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
#[path = "rpt_tests.rs"]
mod tests;
