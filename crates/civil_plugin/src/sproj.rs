// SPDX-License-Identifier: GPL-3.0-or-later
//! What a section view group projects (`RD_SECTIONPROJECT`, Civil 3D's
//! Project Objects to Section View): its COGO points, crossing alignments
//! and drawing objects, as [`ProjSource`]s, and the marks each sample line
//! takes from them ([`civil_engine::section_project`]).

use civil_engine::section::SampleLine;
use civil_engine::section_project::{project, ProjMark, ProjSource};
use civil_engine::Point;
use ocs_plugin_api::host::EntityType;

use crate::project::Project;
use crate::sview::SectionViews;

/// How the projected objects fared over a group's views.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    /// Marks drawn.
    pub placed: usize,
    /// Marks outside their view's width or elevations.
    pub outside: usize,
    /// Places an object reached a sample line without an elevation.
    pub no_z: usize,
    /// Objects within no sample line's swath.
    pub unused: usize,
    /// Saved points, alignments or objects no longer there.
    pub missing: usize,
}

impl Counts {
    /// `N marks placed`, then what was skipped and why.
    pub fn text(&self) -> String {
        let mut s = format!("{} placed", civil_engine::format::plural(self.placed, "mark"));
        let skipped = [
            (self.outside, "outside the views"),
            (self.no_z, "without an elevation"),
            (self.unused, civil_engine::format::one_or(self.unused, "object", "objects near no sample line")),
            (self.missing, "no longer in the project or drawing"),
        ];
        let skipped: Vec<String> = skipped.iter().filter(|(n, _)| *n > 0).map(|(n, why)| format!("{n} {why}")).collect();
        if !skipped.is_empty() {
            s += &format!(" (skipped {})", skipped.join(", "));
        }
        s
    }
}

/// The source a drawing object projects as: a point, a block's insertion
/// point (labelled with the block's name), or a line, polyline or 3D
/// polyline through its vertices (labelled with its layer). A 2D line or
/// polyline (every z 0) takes `elev`, and has no elevation without it; a
/// lightweight polyline with an elevation takes that. `None` for any other
/// kind of entity.
pub fn object_source(e: &EntityType, elev: Option<f64>) -> Option<ProjSource> {
    let layer = e.common().layer.clone();
    let p = |x: f64, y: f64| Point::new(y, x);
    let flat = |v: Vec<(f64, f64, f64)>, closed: bool, own: Option<f64>| {
        let three_d = v.iter().any(|q| q.2 != 0.0);
        let mut vs: Vec<(Point, Option<f64>)> = v.iter().map(|q| (p(q.0, q.1), if three_d { Some(q.2) } else { own.or(elev) })).collect();
        if closed && vs.len() > 2 {
            vs.push(vs[0]);
        }
        (vs.len() >= 2).then(|| ProjSource::Line { vertices: vs, label: layer.clone() })
    };
    match e {
        EntityType::Line(l) => flat(vec![(l.start.x, l.start.y, l.start.z), (l.end.x, l.end.y, l.end.z)], false, None),
        EntityType::LwPolyline(l) => flat(l.vertices.iter().map(|v| (v.location.x, v.location.y, 0.0)).collect(), l.is_closed, (l.elevation != 0.0).then_some(l.elevation)),
        EntityType::Polyline(l) => flat(l.vertices.iter().map(|v| (v.location.x, v.location.y, v.location.z)).collect(), false, None),
        EntityType::Polyline3D(l) => {
            let mut vs: Vec<(Point, Option<f64>)> = l.vertices.iter().map(|v| (p(v.position.x, v.position.y), Some(v.position.z))).collect();
            if l.flags.closed && vs.len() > 2 {
                vs.push(vs[0]);
            }
            (vs.len() >= 2).then_some(ProjSource::Line { vertices: vs, label: layer })
        }
        EntityType::Point(q) => Some(ProjSource::Point { at: p(q.location.x, q.location.y), z: Some(q.location.z), label: layer }),
        EntityType::Insert(i) => Some(ProjSource::Point { at: p(i.insert_point.x, i.insert_point.y), z: Some(i.insert_point.z), label: i.block_name.clone() }),
        _ => None,
    }
}

/// The sources `v` projects: its points (`<number> <description>`), its
/// crossing alignments and the drawing objects `found` (looked up from
/// `v.objects`), and how many saved ones are gone. The view's own
/// alignment never projects onto itself. The points and crossings are
/// read as the Sections window reads them
/// ([`civil_engine::section_project::point_sources`]).
pub fn sources(p: &Project, v: &SectionViews, found: &[EntityType]) -> (Vec<ProjSource>, usize) {
    let (mut out, mut missing) = civil_engine::section_project::point_sources(&p.core(), &v.points);
    for c in &v.crossings {
        match crossing_source(p, c) {
            Some(s) => out.push(s),
            None => missing += 1,
        }
    }
    let objects: Vec<ProjSource> = found.iter().filter_map(|e| object_source(e, v.elev)).collect();
    missing += v.objects.len().saturating_sub(objects.len());
    out.extend(objects);
    for n in &v.featurelines {
        match featureline_source(p, n) {
            Some(s) => out.push(s),
            None => missing += 1,
        }
    }
    (out, missing)
}

/// A feature line's source: marked where it crosses a sample line (as a
/// crossing alignment is), at its elevation there; arcs in chords;
/// labelled with its name; `None` when it is no longer in the project.
pub fn featureline_source(p: &Project, name: &str) -> Option<ProjSource> {
    let fl = civil_engine::featureline::find(&p.dir, name).ok()?;
    Some(featureline_line(&fl))
}

/// [`featureline_source`] for a line in hand.
pub fn featureline_line(fl: &civil_engine::featureline::FeatureLine) -> ProjSource {
    let vertices = fl.points3d(0.05).into_iter().map(|q| (Point::new(q[0], q[1]), Some(q[2]))).collect();
    ProjSource::Crossing { vertices, label: fl.name.clone() }
}

/// A crossing alignment's source, or `None` when the alignment (or its
/// named profile) is no longer in the project.
pub fn crossing_source(p: &Project, c: &crate::pview::CrossingRef) -> Option<ProjSource> {
    civil_engine::section_project::crossing_source(&p.core(), &c.alignment, c.profile.as_deref())
}

/// Each line's marks from `sources` in a `swath` wide strip, with the
/// counts of places without an elevation and of sources that reached no
/// line.
pub fn marks(lines: &[SampleLine], swath: f64, sources: &[ProjSource]) -> (Vec<Vec<ProjMark>>, Counts) {
    let mut counts = Counts::default();
    let mut used = vec![false; sources.len()];
    let per_line = lines
        .iter()
        .map(|l| {
            let mut out = Vec::new();
            for (k, s) in sources.iter().enumerate() {
                let h = project(l, swath, s);
                if !h.marks.is_empty() || h.no_z > 0 {
                    used[k] = true;
                }
                counts.no_z += h.no_z;
                out.extend(h.marks);
            }
            out
        })
        .collect();
    counts.unused = used.iter().filter(|u| !**u).count();
    (per_line, counts)
}

/// `v`'s swath width.
pub fn swath(v: &SectionViews) -> f64 {
    v.swath.unwrap_or(civil_engine::section_project::DEFAULT_SWATH)
}
