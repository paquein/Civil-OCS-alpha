// SPDX-License-Identifier: GPL-3.0-or-later
//! The reports' data, as [`Report`]s built from engine objects (after Civil
//! 3D's Toolbox reports): alignments, profiles, corridors, mass haul,
//! surfaces and COGO points. Each builder is headless and takes what the
//! plugin (or the Report Creator) already loaded; nothing here reads the
//! project folder.

use std::collections::BTreeMap;

use crate::alignment::{Alignment, Element};
use crate::corridor::{CorridorData, CorridorSection};
use crate::format::StationFormat;
use crate::masshaul::MassHaul;
use crate::points::{match_key, shown_description, CogoPoint, DescKey, PointStore};
use crate::profile::{pvi_report, Profile, Pvi};
use crate::report::{Cell, ColKind, Report};
use crate::superelevation::{cross_slopes, CurveSuper, SuperelevationSettings};
use crate::surface::{Analysis, AnalysisKind, Definition, SurfaceData, Tin};
use crate::Point;

/// What every report's header names: the project, the date, and how
/// stations read.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub project: String,
    pub date: String,
    pub stations: StationFormat,
}

impl Meta {
    pub fn new(project: &str, date: &str) -> Self {
        Self { project: project.to_owned(), date: date.to_owned(), stations: StationFormat::default() }
    }

    /// A report titled `title` with the project, `object` (`Alignment: L1`)
    /// and date header lines.
    pub fn report(&self, title: &str, object: Option<(&str, &str)>) -> Report {
        let mut r = Report::new(title).stations(self.stations).header("Project", self.project.clone());
        if let Some((k, v)) = object {
            r = r.header(k, v);
        }
        r.header("Date", self.date.clone())
    }
}

/// A displayed station range (either end open) and a step, as the reports'
/// FROM=, TO= and STEP= give them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Range {
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub step: Option<f64>,
}

impl Range {
    /// Whether displayed station `s` of `a` lies in the range (compared as
    /// internal stations, so equations don't matter).
    pub fn holds(&self, a: &Alignment, s: f64) -> bool {
        let i = a.station_to_internal(s);
        self.from.is_none_or(|f| i >= a.station_to_internal(f) - 1e-6) && self.to.is_none_or(|t| i <= a.station_to_internal(t) + 1e-6)
    }

    /// Refuse a range lying entirely outside alignment `a` (a report would
    /// give no rows): the message names the alignment's station range.
    /// A range that overlaps the alignment, or an open one, passes.
    pub fn check_on(&self, a: &Alignment, f: &StationFormat) -> Result<(), String> {
        if self.from.is_none() && self.to.is_none() {
            return Ok(());
        }
        let (lo, hi) = (a.internal_start(), a.station_to_internal(a.sta_end()));
        let before = self.to.is_some_and(|t| a.station_to_internal(t) < lo - 1e-6);
        let after = self.from.is_some_and(|s| a.station_to_internal(s) > hi + 1e-6);
        if before || after {
            let name = a.name.as_deref().unwrap_or("the alignment");
            return Err(format!(
                "Stations {} lie outside {name}, which runs from {} to {}: change FROM=/TO=",
                self.text(f),
                f.format(a.internal_to_station(lo)),
                f.format(a.internal_to_station(hi))
            ));
        }
        Ok(())
    }

    /// Whether internal station `i` lies in the range.
    pub fn holds_internal(&self, a: &Alignment, i: f64) -> bool {
        self.holds(a, a.internal_to_station(i))
    }

    /// Header text: `0+100.00 to 0+300.00, every 20 m`, or `whole length`.
    pub fn text(&self, f: &StationFormat) -> String {
        let mut t = match (self.from, self.to) {
            (None, None) => "whole length".to_owned(),
            (Some(a), None) => format!("from {}", f.format(a)),
            (None, Some(b)) => format!("to {}", f.format(b)),
            (Some(a), Some(b)) => format!("{} to {}", f.format(a), f.format(b)),
        };
        if let Some(s) = self.step {
            t.push_str(&format!(", every {s} m"));
        }
        t
    }
}

fn name(a: &Alignment) -> &str {
    a.name.as_deref().unwrap_or("")
}

// ── Alignments ──────────────────────────────────────────────────────────

/// Station equations: back and ahead stations, where they fall along the
/// alignment, and the gain or loss each makes.
pub fn station_equations(m: &Meta, a: &Alignment) -> Report {
    let mut r = m
        .report("Station Equations", Some(("Alignment", name(a))))
        .col("Equation", ColKind::Int)
        .col("Station Back", ColKind::station())
        .col("Station Ahead", ColKind::station())
        .col("Distance Along", ColKind::metres())
        .col("Increase", ColKind::metres())
        .col("Description", ColKind::Text);
    let s0 = a.internal_start();
    for (i, e) in a.station_equations.iter().enumerate() {
        r.row(vec![(i + 1).into(), e.sta_back.into(), e.sta_ahead.into(), (e.sta_internal - s0).into(), e.adjustment().into(), e.desc.clone().unwrap_or_default().into()]);
    }
    if a.station_equations.is_empty() {
        r.note("The alignment has no station equations.");
    }
    r
}

/// Design speeds: each speed from its station to the next one's (or the
/// end).
pub fn design_speeds(m: &Meta, a: &Alignment) -> Report {
    let mut r = m
        .report("Design Speeds", Some(("Alignment", name(a))))
        .col("No.", ColKind::Int)
        .col("Start Station", ColKind::station())
        .col("End Station", ColKind::station())
        .col("Length", ColKind::metres())
        .col("Design Speed", ColKind::num(0, "km/h"));
    let end = a.station_to_internal(a.sta_end());
    for (i, &(s, v)) in a.design_speeds.iter().enumerate() {
        let next = a.design_speeds.get(i + 1).map_or(end, |n| n.0);
        r.row(vec![(i + 1).into(), a.internal_to_station(s).into(), a.internal_to_station(next).into(), (next - s).into(), v.into()]);
    }
    if a.design_speeds.is_empty() {
        r.note("The alignment has no design speeds.");
    }
    r
}

/// The superelevation critical stations of each curve, with the left and
/// right cross slopes there.
pub fn super_stations(m: &Meta, a: &Alignment, s: &SuperelevationSettings, curves: &[CurveSuper]) -> Report {
    const POINTS: [&str; 8] = ["Begin normal crown", "Level crown", "Reverse crown", "Begin full super", "End full super", "Reverse crown out", "Level crown out", "End normal crown"];
    let mut r = m
        .report("Superelevation Critical Stations", Some(("Alignment", name(a))))
        .col("Curve", ColKind::Int)
        .col("Station", ColKind::station())
        .col("Critical Point", ColKind::Text)
        .col("Left Slope", ColKind::num(3, "%"))
        .col("Right Slope", ColKind::num(3, "%"));
    for (i, c) in curves.iter().enumerate() {
        let side = if c.side == crate::alignment::Side::Right { "right" } else { "left" };
        r.group(format!("Curve {} ({side}, R {:.3} m, e {:.2} %)", i + 1, c.radius, c.e_design));
        let mut pts: Vec<(f64, &str)> = c.stations().into_iter().zip(POINTS).collect();
        pts.sort_by(|x, y| x.0.total_cmp(&y.0));
        for (st, label) in pts {
            let (l, rr) = cross_slopes(curves, s, st);
            r.row(vec![(i + 1).into(), a.internal_to_station(st).into(), label.into(), l.into(), rr.into()]);
        }
    }
    if curves.is_empty() {
        r.note("No superelevated curves.");
    }
    r
}

/// Station and offset of COGO points from the alignment, sorted by station
/// (Civil 3D's Incremental Station/Offset of points). Points beside no
/// element are listed last with no station.
pub fn point_station_offsets(m: &Meta, a: &Alignment, points: &[&CogoPoint], range: &Range) -> Report {
    let mut r = m
        .report("Points Station/Offset", Some(("Alignment", name(a))))
        .col("Point", ColKind::Int)
        .col("Station", ColKind::station())
        .col("Offset", ColKind::metres())
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres())
        .col("Elevation", ColKind::metres())
        .col("Description", ColKind::Text);
    let mut rows: Vec<(Option<(f64, f64)>, &CogoPoint)> = points.iter().map(|p| (a.station_offset(p.point()), *p)).collect();
    rows.retain(|(so, _)| match so {
        Some((s, _)) => range.holds(a, *s),
        None => range.from.is_none() && range.to.is_none(),
    });
    rows.sort_by(|x, y| match (x.0, y.0) {
        (Some(p), Some(q)) => a.station_to_internal(p.0).total_cmp(&a.station_to_internal(q.0)).then(x.1.number.cmp(&y.1.number)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => x.1.number.cmp(&y.1.number),
    });
    for (so, p) in rows {
        r.row(vec![p.number.into(), so.map(|v| v.0).into(), so.map(|v| v.1).into(), p.northing.into(), p.easting.into(), p.elevation.into(), p.desc.clone().into()]);
    }
    r
}

/// The alignment's circular curves only: stations, radius, length, delta,
/// chord, tangent and turn.
pub fn curves_only(m: &Meta, a: &Alignment) -> Report {
    let mut r = m
        .report("Alignment Curves", Some(("Alignment", name(a))))
        .col("Curve", ColKind::Int)
        .col("PC Station", ColKind::station())
        .col("PT Station", ColKind::station())
        .col("Radius", ColKind::metres())
        .col_total("Length", ColKind::metres())
        .col("Delta", ColKind::Angle)
        .col("Chord", ColKind::metres())
        .col("Chord Bearing", ColKind::Bearing)
        .col("Tangent", ColKind::metres())
        .col("Turn", ColKind::Text);
    let mut k = 0usize;
    for e in &a.elements {
        let Element::Curve(c) = e else { continue };
        k += 1;
        let pc = c.sta_start;
        let pt = a.internal_to_station(a.station_to_internal(pc) + c.length);
        let bearing = (c.end.e - c.start.e).atan2(c.end.n - c.start.n);
        let turn = if c.rotation == crate::alignment::Rotation::Cw { "Right" } else { "Left" };
        r.row(vec![k.into(), pc.into(), pt.into(), c.radius.into(), c.length.into(), c.delta.to_degrees().into(), c.chord.into(), bearing.into(), c.tangent.into(), turn.into()]);
    }
    if k == 0 {
        r.note("The alignment has no curves.");
    }
    r
}

/// Where other alignments cross this one: its station, the other's name
/// and station, and the point.
pub fn crossings(m: &Meta, a: &Alignment, others: &[&Alignment]) -> Report {
    let mut r = m
        .report("Alignment Crossings", Some(("Alignment", name(a))))
        .col("Station", ColKind::station())
        .col("Crossing Alignment", ColKind::Text)
        .col("Its Station", ColKind::station())
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres());
    let mut rows: Vec<(f64, &str, f64, Point)> = Vec::new();
    for b in others {
        if let Ok(found) = crate::alignment::build::alignment_crossings(a, b) {
            rows.extend(found.into_iter().map(|(sa, sb, p)| (sa, name(b), sb, p)));
        }
    }
    rows.sort_by(|x, y| a.station_to_internal(x.0).total_cmp(&a.station_to_internal(y.0)).then(x.1.cmp(y.1)));
    for (sa, n, sb, p) in rows {
        r.row(vec![sa.into(), n.into(), sb.into(), p.n.into(), p.e.into()]);
    }
    r
}

// ── Profiles ────────────────────────────────────────────────────────────

/// Grade breaks: each PVI's station and elevation, the grades in and out,
/// the change and its vertical curve length.
pub fn grade_breaks(m: &Meta, a: &Alignment, profile: &str, pvis: &[Pvi]) -> Result<Report, String> {
    let rows = pvi_report(pvis).map_err(|e| e.to_string())?;
    let mut r = m
        .report("Profile Grade Breaks", Some(("Profile", &format!("{} / {profile}", name(a)))))
        .col("PVI", ColKind::Int)
        .col("Station", ColKind::station())
        .col("Elevation", ColKind::metres())
        .col("Grade In", ColKind::Grade { decimals: 3 })
        .col("Grade Out", ColKind::Grade { decimals: 3 })
        .col("Grade Change", ColKind::Grade { decimals: 3 })
        .col("Curve Length", ColKind::metres());
    for (i, p) in rows.iter().enumerate() {
        let change = p.grade_in.zip(p.grade_out).map(|(gi, go)| go - gi);
        r.row(vec![(i + 1).into(), a.internal_to_station(p.station).into(), p.elevation.into(), p.grade_in.into(), p.grade_out.into(), change.into(), p.curve.as_ref().map(|c| c.length).into()]);
    }
    Ok(r)
}

/// The stations a stepped report samples: every `step` from the range's
/// start (or `lo`) to its end (or `hi`), both ends included; internal
/// stations within `[lo, hi]`.
pub fn stepped(a: &Alignment, range: &Range, lo: f64, hi: f64, default_step: f64) -> Vec<f64> {
    let step = range.step.filter(|s| *s > 0.0).unwrap_or(default_step);
    let s0 = range.from.map_or(lo, |f| a.station_to_internal(f)).max(lo);
    let s1 = range.to.map_or(hi, |t| a.station_to_internal(t)).min(hi);
    let mut out = Vec::new();
    if s1 < s0 - 1e-9 {
        return out;
    }
    let mut k = 0usize;
    loop {
        let s = s0 + step * k as f64;
        if s > s1 - 1e-6 {
            break;
        }
        out.push(s);
        k += 1;
    }
    out.push(s1);
    out
}

/// Elevations of profile `pa` and profile `pb` along the alignment and
/// their difference (`pa − pb`: FG minus EG is fill when positive), where
/// both have an elevation.
pub fn profile_difference(m: &Meta, a: &Alignment, names: (&str, &str), pa: &Profile, pb: &Profile, range: &Range) -> Report {
    let mut r = m
        .report("Profile Difference", Some(("Profiles", &format!("{} / {} minus {}", name(a), names.0, names.1))))
        .col("Station", ColKind::station())
        .col(names.0, ColKind::metres())
        .col(names.1, ColKind::metres())
        .col("Difference", ColKind::metres());
    r.header.insert(2, ("Stations".into(), range.text(&m.stations)));
    let (lo, hi) = (pa.start().max(pb.start()), pa.end().min(pb.end()));
    for s in stepped(a, range, lo, hi, 20.0) {
        let (Some(za), Some(zb)) = (pa.elevation_at(s), pb.elevation_at(s)) else { continue };
        r.row(vec![a.internal_to_station(s).into(), za.into(), zb.into(), (za - zb).into()]);
    }
    r
}

// ── Corridors ───────────────────────────────────────────────────────────

pub(crate) fn sections_in<'a>(a: &'a Alignment, sections: &'a [CorridorSection], range: &'a Range) -> impl Iterator<Item = &'a CorridorSection> + 'a {
    let mut last: Option<f64> = None;
    let step = range.step.filter(|s| *s > 0.0);
    sections.iter().filter(move |s| {
        if !range.holds(a, s.station) {
            return false;
        }
        let i = a.station_to_internal(s.station);
        // With STEP=, a section at least STEP after the last one kept.
        if let (Some(step), Some(l)) = (step, last) {
            if i < l + step - 1e-6 {
                return false;
            }
        }
        last = Some(i);
        true
    })
}

/// Each point code's offset and elevation at each section (Civil 3D's
/// feature line / point code report).
pub fn point_codes(m: &Meta, a: &Alignment, corridor: &str, sections: &[CorridorSection], range: &Range) -> Report {
    let mut r = m
        .report("Corridor Point Codes", Some(("Corridor", corridor)))
        .col("Station", ColKind::station())
        .col("Code", ColKind::Text)
        .col("Offset", ColKind::metres())
        .col("Elevation", ColKind::metres())
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres());
    r.header.insert(2, ("Stations".into(), range.text(&m.stations)));
    for s in sections_in(a, sections, range) {
        let mut pts: Vec<usize> = (0..s.placed.points.len()).collect();
        pts.sort_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1));
        for i in pts {
            let (code, x, _) = &s.placed.points[i];
            let (p, z) = s.world[i];
            r.row(vec![s.station.into(), s.placed.label(code).into(), (*x).into(), z.into(), p.n.into(), p.e.into()]);
        }
    }
    r
}

/// The outermost point of each side of a section (its daylight, or the
/// assembly's edge) and the slope of the link reaching it, as rise/run.
fn side_edges(s: &CorridorSection) -> [Option<(usize, Option<f64>)>; 2] {
    let pl = &s.placed;
    let edge = |left: bool| -> Option<(usize, Option<f64>)> {
        let i = (0..pl.points.len()).filter(|&i| if left { pl.points[i].1 < -1e-9 } else { pl.points[i].1 > 1e-9 }).max_by(|&i, &j| pl.points[i].1.abs().total_cmp(&pl.points[j].1.abs()))?;
        // The link into it from the point nearest the centre.
        let other = pl.links.iter().filter_map(|&(p, q)| if p == i { Some(q) } else if q == i { Some(p) } else { None }).min_by(|&p, &q| pl.points[p].1.abs().total_cmp(&pl.points[q].1.abs()));
        let slope = other.and_then(|o| {
            let dx = pl.points[i].1 - pl.points[o].1;
            (dx.abs() > 1e-9).then(|| (s.world[i].1 - s.world[o].1) / dx.abs())
        });
        Some((i, slope))
    };
    [edge(true), edge(false)]
}

/// Civil 3D's slope stake report: at each section, every point code's
/// offset and elevation, the ground there and the cut (−) or fill (+) to
/// it, then each side's daylight with its offset and slope.
pub fn slope_stakes(m: &Meta, a: &Alignment, corridor: &str, surface: &str, sections: &[CorridorSection], ground: &dyn Fn(Point) -> Option<f64>, range: &Range) -> Report {
    let mut r = m
        .report("Slope Stake Report", Some(("Corridor", corridor)))
        .col("Station", ColKind::station())
        .col("Code", ColKind::Text)
        .col("Offset", ColKind::metres())
        .col("Elevation", ColKind::metres())
        .col("Ground", ColKind::metres())
        .col("Cut/Fill", ColKind::metres())
        .col("Slope", ColKind::Grade { decimals: 2 });
    r.header.insert(2, ("Target surface".into(), surface.to_owned()));
    r.header.insert(3, ("Stations".into(), range.text(&m.stations)));
    for s in sections_in(a, sections, range) {
        r.group(format!("Station {}", m.stations.format(s.station)));
        let mut pts: Vec<usize> = (0..s.placed.points.len()).collect();
        pts.sort_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1));
        for i in pts {
            let (code, x, _) = &s.placed.points[i];
            let (p, z) = s.world[i];
            let g = ground(p);
            r.row(vec![s.station.into(), s.placed.label(code).into(), (*x).into(), z.into(), g.into(), g.map(|g| z - g).into(), Cell::Empty]);
        }
        for (side, e) in ["Daylight Left", "Daylight Right"].into_iter().zip(side_edges(s)) {
            let Some((i, slope)) = e else { continue };
            let (p, z) = s.world[i];
            let g = ground(p);
            r.row(vec![s.station.into(), side.into(), s.placed.points[i].1.into(), z.into(), g.into(), g.map(|g| z - g).into(), slope.into()]);
        }
    }
    r
}

/// The corridor's regions: stations, length, assembly and frequency.
pub fn regions(m: &Meta, a: &Alignment, c: &CorridorData) -> Report {
    let mut r = m
        .report("Corridor Regions", Some(("Corridor", &c.name)))
        .col("Region", ColKind::Int)
        .col("Start Station", ColKind::station())
        .col("End Station", ColKind::station())
        .col_total("Length", ColKind::metres())
        .col("Assembly", ColKind::Text)
        .col("Frequency", ColKind::metres())
        .col("Overrides", ColKind::Int);
    r.header.insert(2, ("Baseline".into(), format!("{} / {}", c.alignment, c.profile)));
    for (i, g) in c.effective_regions(a).iter().enumerate() {
        let len = a.station_to_internal(g.end) - a.station_to_internal(g.start);
        r.row(vec![(i + 1).into(), g.start.into(), g.end.into(), len.into(), g.assembly.clone().into(), g.frequency.unwrap_or(c.frequency).into(), g.overrides.len().into()]);
    }
    r
}

/// Each shape material's area at each section, the materials as columns.
pub fn shape_areas(m: &Meta, a: &Alignment, corridor: &str, sections: &[CorridorSection], range: &Range) -> Report {
    let mut materials: Vec<String> = Vec::new();
    for s in sections {
        for (_, mat, _) in &s.placed.shapes {
            if !materials.contains(mat) {
                materials.push(mat.clone());
            }
        }
    }
    let mut r = m.report("Corridor Shape Areas", Some(("Corridor", corridor))).col("Station", ColKind::station());
    for mat in &materials {
        r = r.col(mat, ColKind::num(3, "m²"));
    }
    r = r.col("All Shapes", ColKind::num(3, "m²")).col("Links", ColKind::Int).col("Link Length", ColKind::metres());
    r.header.insert(2, ("Stations".into(), range.text(&m.stations)));
    for s in sections_in(a, sections, range) {
        let areas = s.placed.material_areas();
        let mut row: Vec<Cell> = vec![s.station.into()];
        let mut all = 0.0;
        for mat in &materials {
            let v = areas.iter().find(|x| &x.0 == mat).map_or(0.0, |x| x.1);
            all += v;
            row.push(v.into());
        }
        let pl = &s.placed;
        let len: f64 = pl.links.iter().map(|&(p, q)| (pl.points[p].1 - pl.points[q].1).hypot(pl.points[p].2 - pl.points[q].2)).sum();
        row.extend([all.into(), pl.links.len().into(), len.into()]);
        r.row(row);
    }
    if materials.is_empty() {
        r.note("The corridor's assemblies have no shapes.");
    }
    r
}

/// Every link at each section: its code, its two points (offset and
/// elevation), length and slope. A link is a line in the assembly, so it
/// has no area of its own (Civil 3D gives areas for shapes, and for links
/// only through surfaces built from them); this is the per-link table
/// beside RD_RPTSHAPEAREAS. Each link runs outward, from the end nearer the
/// baseline to the farther one, and its slope is the fall or rise over its
/// width going out (%, + up), as Civil 3D labels link slopes; a vertical
/// link has no slope.
pub fn links(m: &Meta, a: &Alignment, corridor: &str, sections: &[CorridorSection], range: &Range) -> Report {
    let mut r = m
        .report("Corridor Links", Some(("Corridor", corridor)))
        .col("Station", ColKind::station())
        .col("Code", ColKind::Text)
        .col("From", ColKind::Text)
        .col("To", ColKind::Text)
        .col("From Offset", ColKind::metres())
        .col("From Elevation", ColKind::metres())
        .col("To Offset", ColKind::metres())
        .col("To Elevation", ColKind::metres())
        .col_total("Length", ColKind::metres())
        .col("Slope", ColKind::num(2, "%"));
    r.header.insert(2, ("Stations".into(), range.text(&m.stations)));
    for s in sections_in(a, sections, range) {
        let pl = &s.placed;
        let mut rows: Vec<(f64, Vec<Cell>)> = Vec::new();
        for (k, &(p, q)) in pl.links.iter().enumerate() {
            let (Some(pp), Some(qq)) = (pl.points.get(p), pl.points.get(q)) else { continue };
            // Outward: the end nearer the baseline first.
            let (i, j) = if pp.1.abs() <= qq.1.abs() { (p, q) } else { (q, p) };
            let ((ci, xi, _), (cj, xj, _)) = (&pl.points[i], &pl.points[j]);
            let (zi, zj) = (s.world.get(i).map_or(s.grade + pl.points[i].2, |w| w.1), s.world.get(j).map_or(s.grade + pl.points[j].2, |w| w.1));
            let run = (xj - xi).abs();
            let slope: Cell = if run > 1e-9 { (100.0 * (zj - zi) / run).into() } else { Cell::Empty };
            let code = pl.link_codes.get(k).cloned().flatten().unwrap_or_default();
            rows.push((
                xi.min(*xj),
                vec![s.station.into(), code.into(), pl.label(ci).into(), pl.label(cj).into(), (*xi).into(), zi.into(), (*xj).into(), zj.into(), (xj - xi).hypot(zj - zi).into(), slope],
            ));
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, row) in rows {
            r.row(row);
        }
    }
    if r.is_empty() {
        r.note("No links in the range.");
    }
    r
}

// ── Sections ────────────────────────────────────────────────────────────

/// The mass haul analysis' balanced reaches: where each starts and ends,
/// which way the material goes, its volume and haul distance, with the
/// free-haul split when there is one.
pub fn mass_haul_reaches(m: &Meta, a: &Alignment, view: &str, mh: &MassHaul) -> Report {
    let mut r = m
        .report("Mass Haul Table", Some(("Mass haul view", view)))
        .col("Reach", ColKind::Int)
        .col("From", ColKind::station())
        .col("To", ColKind::station())
        .col("Haul", ColKind::Text)
        .col_total("Volume", ColKind::num(1, "m³"))
        .col("Haul Distance", ColKind::num(1, "m"))
        .col_total("Moment", ColKind::num(1, "m³·m"))
        .col_total("Free Haul", ColKind::num(1, "m³"))
        .col_total("Overhaul Volume", ColKind::num(1, "m³"))
        .col_total("Overhaul", ColKind::num(1, "m³·m"));
    r.header.insert(2, ("Alignment".into(), name(a).to_owned()));
    if let Some(f) = mh.freehaul {
        r.header.insert(3, ("Free-haul distance".into(), format!("{f} m")));
    }
    for (i, x) in mh.reaches.iter().enumerate() {
        let haul = match (x.ahead, x.closed) {
            (true, true) => "Ahead",
            (false, true) => "Back",
            (true, false) => "Ahead (open end)",
            (false, false) => "Back (open end)",
        };
        r.row(vec![
            (i + 1).into(),
            a.internal_to_station(x.from).into(),
            a.internal_to_station(x.to).into(),
            haul.into(),
            x.volume.into(),
            x.distance.into(),
            x.moment.into(),
            x.free.map(|f| f.free_volume).into(),
            x.free.map(|f| f.over_volume).into(),
            x.free.map(|f| f.overhaul).into(),
        ]);
    }
    if mh.end > 0.0 {
        r.note(format!("Waste at the end: {:.1} m³.", mh.end));
    } else if mh.end < 0.0 {
        r.note(format!("Borrow at the end: {:.1} m³.", -mh.end));
    }
    r
}

// ── Surfaces ────────────────────────────────────────────────────────────

/// Plan area of each elevation band (`by_slope` false) or slope band of a
/// surface: `ranges` equal bands, or the user's `breaks`.
pub fn surface_bands(m: &Meta, s: &SurfaceData, by_slope: bool, ranges: usize, breaks: Option<Vec<f64>>) -> Report {
    let kind = if by_slope { AnalysisKind::Slope } else { AnalysisKind::Elevation };
    let analysis = Analysis { breaks, ..Analysis::equal(kind, ranges.max(1)) };
    let areas = s.tin.analysis_areas(&analysis);
    let (title, unit) = if by_slope { ("Surface Slope Bands", "%") } else { ("Surface Elevation Bands", "m") };
    let mut r = m
        .report(title, Some(("Surface", &s.name)))
        .col("Band", ColKind::Int)
        .col("Minimum", ColKind::num(3, unit))
        .col("Maximum", ColKind::num(3, unit))
        .col_total("Area", ColKind::num(3, "m²"))
        .col_total("Share", ColKind::num(2, "%"));
    let total = areas.total;
    for (i, &(lo, hi, ar)) in areas.ranges.iter().enumerate() {
        let share = if total > 0.0 { 100.0 * ar / total } else { 0.0 };
        r.row(vec![(i + 1).into(), lo.into(), hi.into(), ar.into(), share.into()]);
    }
    if areas.unclassified > 0.0 {
        r.note(format!("Unclassified (flat) area: {:.3} m².", areas.unclassified));
    }
    r
}

/// Cut, fill and net of each volume surface (comparison minus base).
pub fn volume_summary(m: &Meta, surfaces: &[SurfaceData]) -> Report {
    let mut r = m
        .report("Surface Volumes", None)
        .col("Volume Surface", ColKind::Text)
        .col("Base", ColKind::Text)
        .col("Comparison", ColKind::Text)
        .col_total("Cut", ColKind::num(3, "m³"))
        .col_total("Fill", ColKind::num(3, "m³"))
        .col_total("Net (fill positive)", ColKind::num(3, "m³"))
        .col_total("Area", ColKind::num(3, "m²"));
    for s in surfaces {
        let Some((base, comp)) = s.definition.volume_sources() else { continue };
        // A grid volume surface's volume is its cells' (each node stands
        // for a whole cell), as RD_SURFVOLGRID and a rebuild print it. Its
        // TIN joins the cell centres, so it is half a cell short all round
        // (hunt 3: a 40 × 40 m overlap on a 5 m grid read 1225 m², not 1600).
        let (cut, fill, area) = match &s.definition {
            Definition::GridVolume { grid, .. } => grid.cut_fill(),
            _ => s.tin.cut_fill_volume(),
        };
        r.row(vec![s.name.clone().into(), base.into(), comp.into(), cut.into(), fill.into(), crate::section::net(cut, fill).into(), area.into()]);
    }
    if r.is_empty() {
        r.note("The project has no volume surfaces (RD_SURFVOLGRID, RD_SURFVOLTIN).");
    }
    r
}

/// The surface's points (TIN vertices).
pub fn surface_points(m: &Meta, name: &str, tin: &Tin) -> Report {
    let mut r = m.report("Surface Points", Some(("Surface", name))).col("Vertex", ColKind::Int).col("Northing", ColKind::metres()).col("Easting", ColKind::metres()).col("Elevation", ColKind::metres());
    for (i, v) in tin.vertices.iter().enumerate() {
        r.row(vec![(i + 1).into(), v[0].into(), v[1].into(), v[2].into()]);
    }
    r
}

// ── Points ──────────────────────────────────────────────────────────────

/// The point groups each point is in, by number.
pub(crate) fn groups_of(store: &PointStore) -> BTreeMap<u32, Vec<String>> {
    let mut out: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for g in &store.groups {
        if let Ok(members) = store.members(&g.name) {
            for n in members {
                out.entry(n).or_default().push(g.name.clone());
            }
        }
    }
    out
}

/// The point list: number, northing, easting, elevation, raw and full
/// description, and groups.
pub fn point_list(m: &Meta, store: &PointStore, keys: &[DescKey], points: &[&CogoPoint], group: Option<&str>) -> Report {
    let mut r = m
        .report("Point List", Some(("Points", group.unwrap_or("all points"))))
        .col("Point", ColKind::Int)
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres())
        .col("Elevation", ColKind::metres())
        .col("Raw Description", ColKind::Text)
        .col("Full Description", ColKind::Text)
        .col("Groups", ColKind::Text);
    let groups = groups_of(store);
    for p in points {
        let g = groups.get(&p.number).map(|v| v.join(", ")).unwrap_or_default();
        r.row(vec![p.number.into(), p.northing.into(), p.easting.into(), p.elevation.into(), p.desc.clone().into(), shown_description(keys, &p.desc).into(), g.into()]);
    }
    r
}

/// Inverse between consecutive points of the list: horizontal distance,
/// bearing, height difference, grade and slope distance.
pub fn point_inverse(m: &Meta, points: &[&CogoPoint], group: Option<&str>) -> Report {
    let mut r = m
        .report("Point Inverse", Some(("Points", group.unwrap_or("all points"))))
        .col("From", ColKind::Int)
        .col("To", ColKind::Int)
        .col_total("Distance", ColKind::metres())
        .col("Bearing", ColKind::Bearing)
        .col("Elev. Change", ColKind::metres())
        .col("Grade", ColKind::Grade { decimals: 3 })
        .col_total("Slope Distance", ColKind::metres());
    for w in points.windows(2) {
        let (p, q) = (w[0], w[1]);
        let (dn, de) = (q.northing - p.northing, q.easting - p.easting);
        let d = dn.hypot(de);
        let dz = p.elevation.zip(q.elevation).map(|(a, b)| b - a);
        let bearing = if d > 1e-12 { Cell::Num(de.atan2(dn)) } else { Cell::Empty };
        let grade = dz.filter(|_| d > 1e-12).map(|z| z / d);
        let slope = dz.map_or(d, |z| d.hypot(z));
        r.row(vec![p.number.into(), q.number.into(), d.into(), bearing, dz.into(), grade.into(), slope.into()]);
    }
    if points.len() < 2 {
        r.note("An inverse needs at least two points.");
    }
    r
}

/// How many points each description key matches; points no key matches
/// are counted by their first word.
pub fn desc_key_summary(m: &Meta, keys: &[DescKey], points: &[&CogoPoint]) -> Report {
    let mut r = m.report("Description Key Summary", None).col("Code", ColKind::Text).col("Matched By", ColKind::Text).col("Layer", ColKind::Text).col_total("Points", ColKind::Int);
    let mut by_key: Vec<usize> = vec![0; keys.len()];
    let mut loose: BTreeMap<String, usize> = BTreeMap::new();
    for p in points {
        match match_key(keys, &p.desc) {
            Some(k) => {
                let i = keys.iter().position(|x| std::ptr::eq(x, k)).expect("a key of the list");
                by_key[i] += 1;
            }
            None => *loose.entry(p.desc.split_whitespace().next().unwrap_or("").to_uppercase()).or_default() += 1,
        }
    }
    for (k, n) in keys.iter().zip(by_key) {
        r.row(vec![k.code.clone().into(), "key".into(), k.layer.clone().unwrap_or_default().into(), n.into()]);
    }
    for (code, n) in loose {
        let code = if code.is_empty() { "(no description)".to_owned() } else { code };
        r.row(vec![code.into(), "no key".into(), Cell::Empty, n.into()]);
    }
    r
}

#[cfg(test)]
#[path = "report_sources_tests.rs"]
mod tests;
