// SPDX-License-Identifier: GPL-3.0-or-later
//! Objects projected onto a sample line (Civil 3D's Project Objects to
//! Section View). Headless: the plugin turns COGO points, drawing objects
//! and crossing alignments into [`ProjSource`]s, and each sample line takes
//! what lies in its swath as (offset, elevation) marks.
//!
//! The swath is a strip `swath` metres wide centred on the sample line
//! (half before it, half after it, measured square to the line) and as
//! long as the line. A point in it projects square onto the line at its own
//! elevation. A line or polyline projects where it crosses the sample line
//! (elevation interpolated between its vertices); one that does not cross
//! it projects its vertices that lie in the swath.

use serde::Deserialize;

use crate::alignment::Alignment;
use crate::project::Project;
use crate::section::SampleLine;
use crate::Point;

/// The swath a section view group takes when none is set: 10 m, half
/// before and half after each sample line.
pub const DEFAULT_SWATH: f64 = 10.0;

/// The file the section view groups are kept in (written by the plugin).
pub const VIEWS_FILE: &str = "sectionviews.json";

/// What one section view group projects, as `sectionviews.json` holds it:
/// the fields the projection needs, the layout's own left out. The plugin
/// writes the file; the Sections window reads it with this.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Projected {
    pub alignment: String,
    pub group: String,
    /// COGO point numbers.
    pub points: Vec<u32>,
    /// Crossing alignments, each with the profile giving its elevation.
    pub crossings: Vec<Crossing>,
    /// Handles (hex) of drawing objects: only a drawing can look them up.
    pub objects: Vec<String>,
    pub swath: Option<f64>,
    pub elev: Option<f64>,
}

/// A crossing alignment, and the profile marking its elevation.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Crossing {
    pub alignment: String,
    pub profile: Option<String>,
}

impl Projected {
    /// The swath width ([`DEFAULT_SWATH`] unset).
    pub fn swath(&self) -> f64 {
        self.swath.unwrap_or(DEFAULT_SWATH)
    }
}

/// Every section view group of the project that projects something onto
/// alignment `alignment`'s sample lines (case ignored); none when the file
/// is missing or damaged.
pub fn projected_on(p: &Project, alignment: &str) -> Vec<Projected> {
    let all: Vec<Projected> = crate::damaged::read_or_default(&p.dir.join(VIEWS_FILE));
    all.into_iter().filter(|v| v.alignment.eq_ignore_ascii_case(alignment) && (!v.points.is_empty() || !v.crossings.is_empty())).collect()
}

/// The COGO points `numbers` as sources labelled `<number> <description>`
/// (the description as the key set shows it), and how many are no longer
/// points.
pub fn point_sources(p: &Project, numbers: &[u32]) -> (Vec<ProjSource>, usize) {
    if numbers.is_empty() {
        return (Vec::new(), 0);
    }
    let store = p.points().unwrap_or_default();
    let keys = p.desc_keys();
    let mut out = Vec::new();
    let mut missing = 0;
    for n in numbers {
        match store.get(*n) {
            Some(q) => {
                let desc = crate::points::shown_description(&keys, &q.desc);
                let label = if desc.is_empty() { q.number.to_string() } else { format!("{} {desc}", q.number) };
                out.push(ProjSource::Point { at: Point::new(q.northing, q.easting), z: q.elevation, label });
            }
            None => missing += 1,
        }
    }
    (out, missing)
}

/// An alignment as a line through its plan chords, each at `profile`'s
/// elevation there (`None` without a profile or beyond its ends),
/// labelled with its name.
pub fn alignment_source(other: &Alignment, name: &str, profile: Option<&crate::profile::Profile>) -> crate::Result<ProjSource> {
    let vertices = other.chords(0.0, 0.5)?.into_iter().map(|(s, q)| (q, profile.and_then(|f| f.elevation_at(s)))).collect();
    Ok(ProjSource::Crossing { vertices, label: name.to_owned() })
}

/// A crossing alignment's source, or `None` when the alignment (or its
/// named profile) is no longer in the project.
pub fn crossing_source(p: &Project, alignment: &str, profile: Option<&str>) -> Option<ProjSource> {
    let other = Alignment::new(&p.alignment_stored(alignment).ok()?).ok()?;
    let profile = match profile {
        Some(n) => Some(p.profiles(alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(n))?.profile().ok()?),
        None => None,
    };
    alignment_source(&other, alignment, profile.as_ref()).ok()
}

/// What a group projects from the project alone (its points and crossing
/// alignments; its drawing objects need the drawing), and how many saved
/// ones are gone.
pub fn project_sources(p: &Project, v: &Projected) -> (Vec<ProjSource>, usize) {
    let (mut out, mut missing) = point_sources(p, &v.points);
    for c in &v.crossings {
        match crossing_source(p, &c.alignment, c.profile.as_deref()) {
            Some(s) => out.push(s),
            None => missing += 1,
        }
    }
    (out, missing)
}

/// Something to project onto sample lines, in plan (northing, easting).
#[derive(Debug, Clone, PartialEq)]
pub enum ProjSource {
    /// A point at its elevation (`None`: it has none).
    Point { at: Point, z: Option<f64>, label: String },
    /// A line through its vertices, each with its elevation (`None` on a 2D
    /// line with no elevation given).
    Line { vertices: Vec<(Point, Option<f64>)>, label: String },
    /// A crossing alignment (`ALIGN=`): marked only where it crosses a
    /// sample line, never at its vertices in the swath as a drawn line is
    /// (an alignment's chords would mark every half metre).
    Crossing { vertices: Vec<(Point, Option<f64>)>, label: String },
}

impl ProjSource {
    pub fn label(&self) -> &str {
        match self {
            Self::Point { label, .. } | Self::Line { label, .. } | Self::Crossing { label, .. } => label,
        }
    }
}

/// A projected object on one sample line: offset (right positive) and
/// elevation.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjMark {
    pub offset: f64,
    pub z: f64,
    pub label: String,
}

/// What one source left on one sample line: its marks, and how many places
/// it reached the line without an elevation.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LineHits {
    pub marks: Vec<ProjMark>,
    pub no_z: usize,
}

/// The sample line's frame: centre, unit vector towards the right end, and
/// the offsets of its ends (left negative).
fn frame(line: &SampleLine) -> ((f64, f64), (f64, f64), f64, f64) {
    let c = (line.center.e, line.center.n);
    let (dx, dy) = (line.right.e - line.left.e, line.right.n - line.left.n);
    let len = dx.hypot(dy).max(1e-12);
    let u = (dx / len, dy / len);
    let l = line.center.distance(line.left);
    let r = line.center.distance(line.right);
    (c, u, -l, r)
}

/// (offset along the line, distance square to it, signed) of a plan point.
fn local(c: (f64, f64), u: (f64, f64), p: Point) -> (f64, f64) {
    let (x, y) = (p.e - c.0, p.n - c.1);
    (x * u.0 + y * u.1, x * u.1 - y * u.0)
}

/// Project `src` onto `line` with a swath `swath` metres wide.
pub fn project(line: &SampleLine, swath: f64, src: &ProjSource) -> LineHits {
    const TOL: f64 = 1e-9;
    let (c, u, lo, hi) = frame(line);
    let half = swath.max(0.0) / 2.0;
    let in_swath = |o: f64, d: f64| d.abs() <= half + TOL && o >= lo - TOL && o <= hi + TOL;
    let mut out = LineHits::default();
    let put = |o: f64, z: Option<f64>, label: &str, out: &mut LineHits| match z.filter(|z| z.is_finite()) {
        Some(z) => out.marks.push(ProjMark { offset: o, z, label: label.to_owned() }),
        None => out.no_z += 1,
    };
    match src {
        ProjSource::Point { at, z, label } => {
            let (o, d) = local(c, u, *at);
            if in_swath(o, d) {
                put(o, *z, label, &mut out);
            }
        }
        ProjSource::Line { vertices, label } | ProjSource::Crossing { vertices, label } => {
            let cross_only = matches!(src, ProjSource::Crossing { .. });
            let loc: Vec<(f64, f64, Option<f64>)> = vertices.iter().map(|(p, z)| {
                let (o, d) = local(c, u, *p);
                (o, d, *z)
            }).collect();
            let mut crossed = false;
            let mut last: Option<f64> = None;
            for w in loc.windows(2) {
                let ((o0, d0, z0), (o1, d1, z1)) = (w[0], w[1]);
                // Half-open sides: a vertex on the line is crossed once by
                // a line passing through it, and not by one only touching.
                if (d0 > 0.0) == (d1 > 0.0) {
                    continue;
                }
                let t = d0 / (d0 - d1);
                let o = o0 + t * (o1 - o0);
                if o < lo - TOL || o > hi + TOL || last.is_some_and(|p| (p - o).abs() < 1e-9) {
                    continue;
                }
                last = Some(o);
                crossed = true;
                let z = match (z0, z1) {
                    (Some(a), Some(b)) => Some(a + t * (b - a)),
                    _ => None,
                };
                put(o, z, label, &mut out);
            }
            if !crossed && !cross_only {
                for &(o, d, z) in &loc {
                    if in_swath(o, d) {
                        put(o, z, label, &mut out);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_groups_are_read_from_the_views_file_with_their_points() {
        let dir = crate::test_support::TempDir::new("sproj-read");
        let p = Project::new("T", dir.path());
        std::fs::write(
            dir.join(VIEWS_FILE),
            r#"[{"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1,"points":[1,2],"swath":20},
               {"alignment":"Main Road","group":"Bare","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1},
               {"alignment":"Other","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1,"points":[1]}]"#,
        )
        .unwrap();
        std::fs::write(dir.join("points.json"), r#"{"points":[{"number":1,"northing":10,"easting":2,"elevation":3,"desc":"TP"}]}"#).unwrap();
        let v = projected_on(&p, "main road");
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].group.as_str(), v[0].swath()), ("SL", 20.0));
        let (src, missing) = project_sources(&p, &v[0]);
        assert_eq!(missing, 1);
        assert_eq!(src, vec![ProjSource::Point { at: Point::new(10.0, 2.0), z: Some(3.0), label: "1 TP".into() }]);
    }

    /// A sample line across a north-running alignment at northing 100:
    /// left end to the west, right end to the east.
    fn line() -> SampleLine {
        SampleLine { station: 100.0, left: Point::new(100.0, -20.0), center: Point::new(100.0, 0.0), right: Point::new(100.0, 20.0) }
    }

    fn pt(n: f64, e: f64, z: Option<f64>) -> ProjSource {
        ProjSource::Point { at: Point::new(n, e), z, label: "P".into() }
    }

    #[test]
    fn a_point_in_the_swath_projects_at_its_offset_and_elevation() {
        let h = project(&line(), 10.0, &pt(104.0, 7.5, Some(12.5)));
        assert_eq!(h.marks, vec![ProjMark { offset: 7.5, z: 12.5, label: "P".into() }]);
        let h = project(&line(), 10.0, &pt(97.0, -3.0, Some(10.0)));
        assert_eq!(h.marks[0].offset, -3.0);
    }

    #[test]
    fn a_point_outside_the_swath_or_beyond_the_ends_is_not_projected() {
        assert!(project(&line(), 10.0, &pt(105.5, 0.0, Some(1.0))).marks.is_empty());
        assert!(project(&line(), 10.0, &pt(100.0, 25.0, Some(1.0))).marks.is_empty());
        // A wider swath reaches it.
        assert_eq!(project(&line(), 12.0, &pt(105.5, 0.0, Some(1.0))).marks.len(), 1);
    }

    #[test]
    fn a_point_without_an_elevation_is_counted() {
        let h = project(&line(), 10.0, &pt(100.0, 1.0, None));
        assert!(h.marks.is_empty());
        assert_eq!(h.no_z, 1);
    }

    #[test]
    fn a_3d_polyline_projects_where_it_crosses_with_interpolated_elevation() {
        // From (90, 5, z 10) to (110, 5, z 14): crosses at offset 5, z 12.
        let src = ProjSource::Line { vertices: vec![(Point::new(90.0, 5.0), Some(10.0)), (Point::new(110.0, 5.0), Some(14.0))], label: "L".into() };
        let h = project(&line(), 10.0, &src);
        assert_eq!(h.marks.len(), 1);
        assert!((h.marks[0].offset - 5.0).abs() < 1e-9);
        assert!((h.marks[0].z - 12.0).abs() < 1e-9);
        // A zigzag crossing twice, through a vertex on the line once.
        let src = ProjSource::Line {
            vertices: vec![(Point::new(90.0, -10.0), Some(0.0)), (Point::new(100.0, -5.0), Some(1.0)), (Point::new(110.0, 0.0), Some(2.0)), (Point::new(90.0, 10.0), Some(4.0))],
            label: "Z".into(),
        };
        let h = project(&line(), 10.0, &src);
        let offs: Vec<f64> = h.marks.iter().map(|m| m.offset).collect();
        assert_eq!(offs.len(), 2, "{offs:?}");
        assert!((offs[0] + 5.0).abs() < 1e-9 && (offs[1] - 5.0).abs() < 1e-9, "{offs:?}");
    }

    #[test]
    fn a_2d_polyline_crossing_has_no_elevation() {
        let src = ProjSource::Line { vertices: vec![(Point::new(90.0, 5.0), None), (Point::new(110.0, 5.0), None)], label: "L".into() };
        let h = project(&line(), 10.0, &src);
        assert!(h.marks.is_empty());
        assert_eq!(h.no_z, 1);
    }

    #[test]
    fn a_polyline_that_does_not_cross_projects_its_vertices_in_the_swath() {
        // Runs along the sample line 2 m before it: never crosses.
        let src = ProjSource::Line { vertices: vec![(Point::new(98.0, -4.0), Some(1.0)), (Point::new(98.0, 4.0), Some(2.0)), (Point::new(80.0, 4.0), Some(3.0))], label: "L".into() };
        let h = project(&line(), 10.0, &src);
        assert_eq!(h.marks.iter().map(|m| (m.offset, m.z)).collect::<Vec<_>>(), vec![(-4.0, 1.0), (4.0, 2.0)]);
        // A crossing beyond the sample line's ends is not a crossing.
        let src = ProjSource::Line { vertices: vec![(Point::new(90.0, 30.0), Some(1.0)), (Point::new(110.0, 30.0), Some(2.0))], label: "L".into() };
        assert_eq!(project(&line(), 10.0, &src), LineHits::default());
    }

    /// A crossing alignment running beside a sample line inside its swath
    /// (its chords every half metre) marks nothing; one crossing it marks
    /// the crossing once.
    #[test]
    fn a_crossing_alignment_marks_only_where_it_crosses() {
        let beside: Vec<(Point, Option<f64>)> = (0..=16).map(|k| (Point::new(98.0, -4.0 + 0.5 * k as f64), Some(1.0))).collect();
        let src = ProjSource::Crossing { vertices: beside, label: "Spur".into() };
        assert_eq!(project(&line(), 10.0, &src), LineHits::default());
        let src = ProjSource::Crossing { vertices: vec![(Point::new(90.0, 5.0), Some(10.0)), (Point::new(110.0, 5.0), Some(14.0))], label: "Spur".into() };
        let h = project(&line(), 10.0, &src);
        assert_eq!(h.marks.len(), 1);
        assert!((h.marks[0].offset - 5.0).abs() < 1e-9 && (h.marks[0].z - 12.0).abs() < 1e-9);
    }
}
