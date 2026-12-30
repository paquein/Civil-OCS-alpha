// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 6: the engine behind the surface edit commands.
//!
//! Each command's edit is applied to a generated points surface and, when
//! the real LandXML file is on this machine, to a surface from it:
//! `RD_SURFRAISE`, `RD_SURFPTELEV`, `RD_SURFDELPOLY`, `RD_SURFPASTE`,
//! `RD_SURFSIMPLIFY`, `RD_SURFFLAT`, `RD_SURFSMOOTH` (Laplace and natural
//! neighbour, grid and centroids), `RD_SURFADDPT`/`RD_SURFDELPT`,
//! `RD_SURFADDLINE`, `RD_SURFDELLINE` (a pick and a polygon),
//! `RD_SURFSWAP`, `RD_SURFBREAK` (all four kinds) and
//! `RD_SURFBOUNDARY` (outer, hide and show).
//!
//! For every applied edit the test checks: the TIN has no NaN and no
//! triangle naming a missing vertex; it saves, loads and rebuilds to the
//! same TIN within 1e-6; deleting the edit (RD_SURFEDITS `DEL=`) rebuilds
//! the TIN it had without the edit; and a clearly bad input is refused
//! with a clear message and changes nothing.
//!
//! The run's report is `docs/surface-edit-hunt.md`. The archive-free test
//! skips the real surface when `Example Files/260617_11th Ave - Surfs &
//! Align's_RP.xml` is absent.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{self, Assembly, CorridorData, GroundAt, Targets};
use civil_engine::grading::{self, Criteria};
use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::profile::{Profile, ProfileData, Pvi, Source as ProfileSource};
use civil_engine::section::SampleLine;
use civil_engine::surface::{
    Boundary, BoundaryKind, Breakline, BreaklineKind, Definition, GridData, Side, SmoothMethod, SurfaceData, SurfaceEdit, SurfaceLookup, Tin,
    TypedBreakline, SMOOTH_LAMBDA,
};
use civil_engine::Point;
use std::panic::{catch_unwind, AssertUnwindSafe};

// ---- The surfaces ----

/// A 7 × 7 grid 10 m apart (N, E 0..60), jittered so the Delaunay is
/// unique, with a 4 m bump by the north-east corner and a flat 3 × 3
/// plateau at Z 105 in the middle (for Minimize Flat Areas).
fn points() -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    for i in 0..7 {
        for j in 0..7 {
            let jit = ((i * 7 + j * 13) % 5) as f64 * 0.13;
            let (n, e) = (i as f64 * 10.0 + jit, j as f64 * 10.0 - jit / 2.0);
            let z = if (2..=4).contains(&i) && (2..=4).contains(&j) {
                105.0
            } else {
                let bump = 4.0 * (-(((n - 50.0).powi(2) + (e - 50.0).powi(2)) / 500.0)).exp();
                100.0 + 0.02 * n + 0.01 * e + bump
            };
            v.push((Point::new(n, e), z));
        }
    }
    v
}

fn definition(breaklines: Vec<Breakline>) -> Definition {
    Definition::Points { groups: vec!["*".to_owned()], breaklines, contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 }
}

/// The generated surface, built from a point store.
fn generated() -> (SurfaceData, PointStore) {
    let pts = points();
    let mut text = String::new();
    for (k, (p, z)) in pts.iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut store = PointStore::default();
    store.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    let (s, _, _) = SurfaceData::build("EG", definition(vec![]), &store).expect("the generated surface builds");
    (s, store)
}

/// A DEM grid surface: 5 × 5 nodes 10 m apart, a shallow hill.
fn dem_surface() -> (SurfaceData, Source) {
    let text = "\
ncols 5
nrows 5
xllcorner 0
yllcorner 0
cellsize 10
NODATA_value -9999
102 102 102 101 100
102 102 102 103 101
102 102 102 105 102
101 103 105 103 101
100 101 102 101 100
";
    let grid = GridData::from_ascii(text, 1).expect("the ASCII grid reads");
    let (s, _, _) = SurfaceData::build("DEM", Definition::Grid { grid }, &PointStore::default()).expect("the DEM surface builds");
    (s, Source::Grid)
}

/// A corridor surface: the basic lane along a straight 100 m road.
fn corridor_surface() -> (SurfaceData, Source) {
    let g = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).expect("a straight line");
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).expect("a valid alignment");
    let prof = ProfileData {
        name: "FG".into(),
        alignment: "A".into(),
        desc: None,
        source: ProfileSource::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
    .profile()
    .expect("a valid profile");
    let asm = Assembly::basic("Road", 3.6, -2.0, 1.0, -3.0, 2.0, 4.0);
    let d = CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 20.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    let sections = corridor::build(&a, &prof, std::slice::from_ref(&asm), &d, Some(&flat_ground as GroundAt), &Targets::default()).expect("the corridor builds");
    let tin = corridor::surface(&sections).expect("the corridor makes a surface");
    let s = SurfaceData { name: "Corridor".into(), desc: None, definition: Definition::Corridor { corridor: "C".into(), code: None, boundary: None, overhang: None }, style: Default::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin };
    (s, Source::Corridor(Box::new(CorridorInputs { a, prof, asm, d })))
}

/// A grading surface: a 40 × 40 m pad at 100 m, sloping to ground at 99 m.
fn grading_surface() -> (SurfaceData, Source) {
    let ground = Tin::build(
        &[(Point::new(-200.0, -200.0), 99.0), (Point::new(200.0, -200.0), 99.0), (Point::new(200.0, 200.0), 99.0), (Point::new(-200.0, 200.0), 99.0)],
        &[],
        5000.0,
        180.0,
    )
    .expect("the ground builds")
    .0;
    let footprint = vec![[0.0, 0.0, 100.0], [0.0, 40.0, 100.0], [40.0, 40.0, 100.0], [40.0, 0.0, 100.0]];
    let criteria = Criteria::default();
    let g = grading::build(&footprint, &criteria, &ground).expect("the grading builds");
    let s = SurfaceData { name: "Pad".into(), desc: None, definition: Definition::Grading { grading: "Pad".into() }, style: Default::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin: g.tin };
    (s, Source::Grading { footprint, criteria, ground })
}

/// A grid volume surface: `comparison` minus `base` on a 10 m grid. The
/// two source TINs come back with it, so a rebuild can sample them again
/// as the plugin's `resampled` does.
fn grid_volume_surface() -> (SurfaceData, Source) {
    // 5 × 5 points 10 m apart, jittered so the Delaunay is unique; a hill
    // by the middle, and the comparison 1 m below the base at the corners
    // and 3 m above it in the middle (cut and fill).
    let source = |bottom: f64, top: f64| {
        let mut pts = Vec::new();
        for i in 0..5 {
            for j in 0..5 {
                let jit = ((i * 5 + j * 7) % 3) as f64 * 0.1;
                let (n, e) = (i as f64 * 10.0 + jit, j as f64 * 10.0 - jit / 2.0);
                let bump = 4.0 * (-(((n - 20.0).powi(2) + (e - 20.0).powi(2)) / 300.0)).exp();
                pts.push((Point::new(n, e), bottom + bump * top));
            }
        }
        Tin::build(&pts, &[], 5000.0, 180.0).expect("a volume source TIN builds").0
    };
    let base_tin = source(100.0, 0.0);
    let comparison_tin = source(99.0, 1.0);
    let def = Definition::grid_volume("Volume", "EG", "FG", &base_tin, &comparison_tin, 10.0, 10.0).expect("the volume grid samples");
    let (s, _, _) = SurfaceData::build("Volume", def, &PointStore::default()).expect("the volume surface builds");
    (s, Source::Volume { base: base_tin, comparison: comparison_tin })
}

/// The smallest surface of the real 11th Avenue LandXML file, or `None`
/// when the file is not on this machine.
fn real() -> Option<SurfaceData> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Example Files/260617_11th Ave - Surfs & Align's_RP.xml");
    if !path.is_file() {
        return None;
    }
    let xml = std::fs::read_to_string(&path).expect("the LandXML file reads");
    let file = civil_landxml::parse(&xml).expect("the LandXML file parses");
    let s = file.surfaces.into_iter().min_by_key(|s| s.tin.vertices.len())?;
    Some(s)
}

/// Give an imported TIN an outer boundary along its own outline. That
/// keeps a copy of the TIN before the boundary (`SurfaceData::base`), so
/// its edits can be deleted and rebuilt as the commands do (RD_SURFEDITS
/// needs the same).
fn anchor(mut s: SurfaceData) -> SurfaceData {
    let outer = s.tin.boundary().into_iter().max_by_key(|l| l.len());
    let Some(outer) = outer else { return s };
    let Some(b) = Boundary::new("Outline", BoundaryKind::Outer, false, &outer).ok() else { return s };
    s.finish_with(vec![b], vec![], &|_: &str| None).expect("the surface's own outline clips nothing away");
    s
}

// ---- The checks ----

/// The outcome of one command on one surface.
enum Verdict {
    Applied(String),
    Refused(String),
    Bad(String),
}

#[derive(Default)]
struct Tally {
    applied: usize,
    refused: usize,
    bad: Vec<String>,
}

impl Tally {
    fn record(&mut self, surface: &str, command: &str, v: Verdict) {
        match v {
            Verdict::Applied(d) => {
                self.applied += 1;
                println!("{surface}\t{command}\tapplied\t{d}");
            }
            Verdict::Refused(m) => {
                self.refused += 1;
                println!("{surface}\t{command}\trefused\t{m}");
            }
            Verdict::Bad(m) => {
                self.bad.push(format!("{surface}\t{command}\t{m}"));
                println!("{surface}\t{command}\tBAD\t{m}");
            }
        }
    }

    fn finish(&self, title: &str) {
        println!("\n{title}: {} applied, {} refused, {} failed", self.applied, self.refused, self.bad.len());
        assert!(self.bad.is_empty(), "{} command(s) failed:\n{}", self.bad.len(), self.bad.join("\n"));
    }
}

fn payload(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() { (*s).to_owned() } else if let Some(s) = p.downcast_ref::<String>() { s.clone() } else { "a panic with no message".to_owned() }
}

/// A refusal message that says something: not empty, not a placeholder.
fn clear(m: &str) -> bool {
    let m = m.trim();
    m.len() >= 8 && m.chars().any(|c| c.is_alphabetic())
}

/// Save the surface as the project does and load it back.
fn save_load(s: &SurfaceData) -> Result<SurfaceData, String> {
    let json = serde_json::to_string(s).map_err(|e| format!("save: {e}"))?;
    serde_json::from_str(&json).map_err(|e| format!("load: {e}"))
}

/// A corridor surface's inputs, kept for its rebuild.
struct CorridorInputs {
    a: Alignment,
    prof: Profile,
    asm: Assembly,
    d: CorridorData,
}

/// Where a surface's TIN is rebuilt from, before its boundaries and edits.
/// The plugin's `rebuild_surface` reads these from the project; here the
/// test holds the same inputs.
enum Source {
    /// A points surface's store.
    Points(PointStore),
    /// A DEM grid surface, from the grid in its definition.
    Grid,
    /// A grid volume surface's two sources, sampled again on the grid's
    /// spacing (the plugin's `resampled` + `SurfaceData::build`).
    Volume { base: Tin, comparison: Tin },
    /// A corridor surface's inputs.
    Corridor(Box<CorridorInputs>),
    /// A grading surface: its footprint, criteria and ground.
    Grading { footprint: Vec<[f64; 3]>, criteria: Criteria, ground: Tin },
    /// An imported TIN: the surface's own copy before the boundaries and
    /// edits (`SurfaceData::base_tin`).
    Tin,
}

fn flat_ground(_l: &SampleLine) -> Vec<Vec<(f64, f64)>> {
    vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]]
}

/// The TIN `s` is rebuilt from, before its boundaries and edits.
fn source_tin(s: &SurfaceData, source: &Source) -> Result<Tin, String> {
    match (&s.definition, source) {
        (Definition::Points { .. }, Source::Points(store)) => {
            SurfaceData::build(&s.name, s.definition.clone(), store).map(|x| x.0.tin).map_err(|e| e.to_string())
        }
        (Definition::Grid { .. }, Source::Grid) => s.definition.grid().ok_or("a grid surface has no grid")?.to_tin().map_err(|e| e.to_string()),
        // A volume surface samples its two sources again on the same
        // spacing, as RD_SURFREBUILD does, instead of reusing the grid it
        // has stored.
        (Definition::GridVolume { base, comparison, grid }, Source::Volume { base: b, comparison: c }) => {
            let def = Definition::grid_volume(&s.name, base, comparison, b, c, grid.dx, grid.dy).map_err(|e| e.to_string())?;
            SurfaceData::build(&s.name, def, &PointStore::default()).map(|x| x.0.tin).map_err(|e| e.to_string())
        }
        (Definition::Corridor { .. }, Source::Corridor(c)) => {
            let sections = corridor::build(&c.a, &c.prof, std::slice::from_ref(&c.asm), &c.d, Some(&flat_ground as GroundAt), &Targets::default()).map_err(|e| e.to_string())?;
            corridor::surface(&sections).map_err(|e| e.to_string())
        }
        (Definition::Grading { .. }, Source::Grading { footprint, criteria, ground }) => {
            grading::build(footprint, criteria, ground).map(|g| g.tin).map_err(|e| e.to_string())
        }
        (Definition::Tin, Source::Tin) => s.base_tin().ok_or("an imported TIN keeps no copy of itself before its edits".to_owned()),
        _ => Err("the test's source does not match the surface's definition".to_owned()),
    }
}

/// Rebuild a surface from its source, `boundaries` and `edits`, as
/// `RD_SURFEDITS`/`RD_SURFREBUILD` do.
fn rebuild_full(s: &SurfaceData, boundaries: &[Boundary], edits: &[SurfaceEdit], source: &Source, surfaces: SurfaceLookup) -> Result<SurfaceData, String> {
    let mut n = SurfaceData { tin: source_tin(s, source)?, ..s.clone() };
    n.finish_with(boundaries.to_vec(), edits.to_vec(), surfaces).map_err(|e| e.to_string())?;
    Ok(n)
}

fn rebuild(s: &SurfaceData, edits: &[SurfaceEdit], source: &Source, surfaces: SurfaceLookup) -> Result<Tin, String> {
    rebuild_full(s, &s.boundaries, edits, source, surfaces).map(|n| n.tin)
}

/// The same TIN within 1e-6 (vertex order and triangles included).
fn same_tin(got: &Tin, want: &Tin, what: &str) -> Result<(), String> {
    if got.triangles != want.triangles {
        return Err(format!("{what}: triangles differ ({} vs {})", got.triangles.len(), want.triangles.len()));
    }
    if got.vertices.len() != want.vertices.len() {
        return Err(format!("{what}: {} vertices vs {}", got.vertices.len(), want.vertices.len()));
    }
    for (i, (a, b)) in got.vertices.iter().zip(&want.vertices).enumerate() {
        if a.iter().zip(b).any(|(x, y)| (x - y).abs() > 1e-6) {
            return Err(format!("{what}: vertex {} differs ({a:?} vs {b:?})", i + 1));
        }
    }
    Ok(())
}

/// Apply `edit` to `base` and run every check. `None` means the edit was
/// refused with an unclear message.
fn apply_and_check(base: &SurfaceData, edit: &SurfaceEdit, source: &Source, surfaces: SurfaceLookup) -> Verdict {
    let mut s = base.clone();
    if let Err(e) = s.edit_with(edit.clone(), surfaces) {
        let m = e.to_string();
        return if clear(&m) { Verdict::Refused(m) } else { Verdict::Bad(format!("refused with an unclear message: {m:?}")) };
    }
    let before = (base.tin.vertices.len(), base.tin.triangles.len());
    let after = (s.tin.vertices.len(), s.tin.triangles.len());
    let changed = if s.tin == base.tin { "unchanged" } else { "changed" };
    if let Err(e) = s.tin.check() {
        return Verdict::Bad(format!("bad TIN after the edit: {e}"));
    }
    let loaded = match save_load(&s) {
        Ok(l) => l,
        Err(e) => return Verdict::Bad(e),
    };
    if let Err(e) = same_tin(&loaded.tin, &s.tin, "after save and load") {
        return Verdict::Bad(e);
    }
    match rebuild(&loaded, &loaded.edits, source, surfaces) {
        Ok(t) => {
            if let Err(e) = same_tin(&t, &s.tin, "after save, load and rebuild") {
                return Verdict::Bad(e);
            }
            if let Err(e) = t.check() {
                return Verdict::Bad(format!("bad TIN after the rebuild: {e}"));
            }
        }
        Err(e) => return Verdict::Bad(format!("rebuild: {e}")),
    }
    // RD_SURFEDITS DEL= removes the edit and rebuilds: the result is the
    // TIN without it (here, the base it was applied to).
    match rebuild(base, &base.edits, source, surfaces) {
        Ok(t) => {
            if let Err(e) = same_tin(&t, &base.tin, "with the edit deleted (DEL=)") {
                return Verdict::Bad(e);
            }
        }
        Err(e) => return Verdict::Bad(format!("rebuild without the edit: {e}")),
    }
    Verdict::Applied(format!("{changed}; {} -> {} points, {} -> {} triangles", before.0, after.0, before.1, after.1))
}

fn check_edit(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, edit: SurfaceEdit, source: &Source, surfaces: SurfaceLookup) {
    let v = catch_unwind(AssertUnwindSafe(|| apply_and_check(base, &edit, source, surfaces)))
        .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}

/// A bad input must be refused with a clear message, and change nothing.
fn bad_input(base: &SurfaceData, edit: SurfaceEdit, want: &str, surfaces: SurfaceLookup) -> Verdict {
    let mut s = base.clone();
    match s.edit_with(edit, surfaces) {
        Ok(()) => Verdict::Bad(format!("accepted a bad input (an edit must say '{want}')")),
        Err(e) => {
            let m = e.to_string();
            if !m.contains(want) {
                Verdict::Bad(format!("refused without saying '{want}': {m}"))
            } else if !clear(&m) {
                Verdict::Bad(format!("refused with an unclear message: {m:?}"))
            } else if s.tin != base.tin || s.edits != base.edits {
                Verdict::Bad(format!("a refusal changed the surface: {m}"))
            } else {
                Verdict::Refused(m)
            }
        }
    }
}

fn check_bad(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, edit: SurfaceEdit, want: &str, surfaces: SurfaceLookup) {
    let v = catch_unwind(AssertUnwindSafe(|| bad_input(base, edit, want, surfaces)))
        .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}

// ---- Picks taken from a surface ----

fn bbox_center(t: &Tin) -> Point {
    let (mut n0, mut e0) = (f64::INFINITY, f64::INFINITY);
    let (mut n1, mut e1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for v in &t.vertices {
        (n0, e0, n1, e1) = (n0.min(v[0]), e0.min(v[1]), n1.max(v[0]), e1.max(v[1]));
    }
    Point::new((n0 + n1) / 2.0, (e0 + e1) / 2.0)
}

/// The triangle whose centroid is nearest `p`, as its three vertices.
fn central_triangle(t: &Tin, p: Point) -> [[f64; 3]; 3] {
    let centroid = |tr: &[u32; 3]| {
        let v = tr.map(|i| t.vertices[i as usize]);
        Point::new((v[0][0] + v[1][0] + v[2][0]) / 3.0, (v[0][1] + v[1][1] + v[2][1]) / 3.0)
    };
    let tr = *t
        .triangles
        .iter()
        .min_by(|a, b| centroid(a).distance(p).total_cmp(&centroid(b).distance(p)))
        .expect("a surface with triangles has a central one");
    tr.map(|i| t.vertices[i as usize])
}

fn triangle_center(v: [[f64; 3]; 3]) -> Point {
    Point::new((v[0][0] + v[1][0] + v[2][0]) / 3.0, (v[0][1] + v[1][1] + v[2][1]) / 3.0)
}

/// Two surface points near `p` that no triangle joins: a line between them
/// is not already an edge, so Add Line has to insert it.
fn unconnected_pair(t: &Tin, p: Point) -> ([f64; 3], [f64; 3]) {
    let centroid = |tr: &[u32; 3]| {
        let v = tr.map(|i| t.vertices[i as usize]);
        Point::new((v[0][0] + v[1][0] + v[2][0]) / 3.0, (v[0][1] + v[1][1] + v[2][1]) / 3.0)
    };
    let tr = *t
        .triangles
        .iter()
        .min_by(|a, b| centroid(a).distance(p).total_cmp(&centroid(b).distance(p)))
        .expect("a surface with triangles has a central one");
    let first = tr[0];
    let shares = |j: u32| t.triangles.iter().any(|q| q.contains(&first) && q.contains(&j));
    let other = t
        .vertices
        .iter()
        .enumerate()
        .filter(|(j, _)| *j as u32 != first && !shares(*j as u32))
        .min_by(|(_, a), (_, b)| Point::new(a[0], a[1]).distance(p).total_cmp(&Point::new(b[0], b[1]).distance(p)))
        .map(|(_, v)| *v)
        .expect("a surface has a vertex not joined to this one");
    (t.vertices[first as usize], other)
}

fn triangle_size(v: [[f64; 3]; 3]) -> f64 {
    let d = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
    d(v[0], v[1]).max(d(v[1], v[2])).max(d(v[2], v[0]))
}

/// The longer side of the surface's plan bounding box.
fn bbox_size(t: &Tin) -> f64 {
    let (mut n0, mut e0) = (f64::INFINITY, f64::INFINITY);
    let (mut n1, mut e1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for v in &t.vertices {
        (n0, e0, n1, e1) = (n0.min(v[0]), e0.min(v[1]), n1.max(v[0]), e1.max(v[1]));
    }
    (n1 - n0).max(e1 - e0)
}

/// Two surface points near its centre whose line Add Line accepts and
/// inserts (not already an edge, and not through another point). `None`
/// when no such pair is within the nearest few vertices.
fn add_line_pair(t: &Tin) -> Option<(Point, Point)> {
    let c = bbox_center(t);
    let mut verts = t.vertices.clone();
    verts.sort_by(|a, b| Point::new(a[0], a[1]).distance(c).total_cmp(&Point::new(b[0], b[1]).distance(c)));
    verts.truncate(8);
    for (i, a) in verts.iter().enumerate() {
        for b in &verts[i + 1..] {
            let (pa, pb) = (Point::new(a[0], a[1]), Point::new(b[0], b[1]));
            let mut probe = t.clone();
            if probe.add_line(pa, pb, &[]).is_ok_and(|added| added) {
                return Some((pa, pb));
            }
        }
    }
    None
}

fn square(p: Point, r: f64) -> Vec<Point> {
    vec![Point::new(p.n - r, p.e - r), Point::new(p.n - r, p.e + r), Point::new(p.n + r, p.e + r), Point::new(p.n + r, p.e - r)]
}

/// The pasted surface: the central triangle of `base`, raised 2 m.
fn fill_of(base: &SurfaceData) -> Tin {
    let v = central_triangle(&base.tin, bbox_center(&base.tin));
    let pts: Vec<(Point, f64)> = v.iter().map(|q| (Point::new(q[0], q[1]), q[2] + 2.0)).collect();
    Tin::build(&pts, &[], 500.0, 180.0).expect("the pasted surface builds").0
}


/// The picks every surface gets: the triangle nearest its centre, its
/// vertices, and the radius of a polygon round it.
struct Picks {
    c: Point,
    tri: [[f64; 3]; 3],
    mid: Point,
    r: f64,
}

/// Simplify and natural-neighbour smooth with a region polygon: only the
/// points inside it may be removed or added.
fn region_edits(t: &mut Tally, label: &str, base: &SurfaceData, source: &Source, lookup: SurfaceLookup, mid: Point, r: f64) {
    let region = square(mid, r * 1.5);
    let edits = [
        ("RD_SURFSIMPLIFY POLY", SurfaceEdit::Simplify { max_dz: 0.25, keep: None, region: Some(region.clone()) }),
        ("RD_SURFSMOOTH NN GRID POLY", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 2.0, dy: 2.0 }, region: Some(region.clone()) }),
        ("RD_SURFSMOOTH NN CENTROIDS POLY", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: Some(region.clone()) }),
    ];
    for (command, edit) in edits {
        check_edit(t, label, command, base, edit, source, lookup);
    }
}

/// The 15 edits every surface gets, and the clearly bad input for each.
fn standard_edits(t: &mut Tally, label: &str, base: &SurfaceData, source: &Source, lookup: SurfaceLookup) -> Picks {
    let c = bbox_center(&base.tin);
    let tri = central_triangle(&base.tin, c);
    let mid = triangle_center(tri);
    let v0 = Point::new(tri[0][0], tri[0][1]);
    let v1 = Point::new(tri[1][0], tri[1][1]);
    let (a_end, b_end) = match add_line_pair(&base.tin) {
        Some((p, q)) => (p, q),
        None => {
            let (a, b) = unconnected_pair(&base.tin, c);
            (Point::new(a[0], a[1]), Point::new(b[0], b[1]))
        }
    };
    // A polygon that reaches the nearest vertex (so a point pick finds one)
    // and a triangle round it (so a hide boundary has triangles to hide),
    // but leaves the surface standing on a coarse DEM or a pad.
    let nearest = base.tin.vertices.iter().map(|v| Point::new(v[0], v[1]).distance(mid)).fold(f64::INFINITY, f64::min);
    let r = (nearest * 1.5).min(bbox_size(&base.tin) * 0.35).max(1.0);
    let edits: [(&str, SurfaceEdit); 15] = [
        ("RD_SURFRAISE", SurfaceEdit::Raise { dz: 0.75 }),
        ("RD_SURFPTELEV", SurfaceEdit::SetElev { n: v0.n, e: v0.e, z: tri[0][2] + 3.0 }),
        ("RD_SURFDELPOLY", SurfaceEdit::DeleteInPolygon { poly: square(mid, r) }),
        ("RD_SURFPASTE", SurfaceEdit::Paste { surface: "Fill".to_owned() }),
        ("RD_SURFSIMPLIFY", SurfaceEdit::Simplify { max_dz: 0.25, keep: Some(90.0), region: None }),
        ("RD_SURFFLAT", SurfaceEdit::MinimizeFlat { fill_gaps: Some(5.0), swap_edges: true, flat_tris: true, flat_edges: true }),
        ("RD_SURFSMOOTH LAPLACE", SurfaceEdit::Smooth { iterations: 1, lambda: SMOOTH_LAMBDA }),
        ("RD_SURFSMOOTH NN GRID", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 5.0, dy: 5.0 }, region: None }),
        ("RD_SURFSMOOTH NN CENTROIDS", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: None }),
        ("RD_SURFADDPT", SurfaceEdit::AddPoint { n: mid.n, e: mid.e, z: base.tin.elevation_at(mid).expect("the pick is on the surface") + 2.0 }),
        ("RD_SURFDELPT", SurfaceEdit::DeletePoint { n: v1.n, e: v1.e }),
        ("RD_SURFADDLINE", SurfaceEdit::AddLine { a: [a_end.n, a_end.e], b: [b_end.n, b_end.e] }),
        ("RD_SURFDELLINE", SurfaceEdit::DeleteLine { n: mid.n, e: mid.e }),
        ("RD_SURFDELLINE POLY", SurfaceEdit::DeleteLinesInPolygon { poly: square(mid, r) }),
        ("RD_SURFSWAP", SurfaceEdit::SwapEdge { n: mid.n, e: mid.e }),
    ];
    for (command, edit) in edits {
        check_edit(t, label, command, base, edit, source, lookup);
    }
    let far = Point::new(c.n + 5000.0, c.e + 5000.0);
    let bad: [(&str, SurfaceEdit, &str); 15] = [
        ("RD_SURFRAISE", SurfaceEdit::Raise { dz: f64::NAN }, "not a number"),
        ("RD_SURFPTELEV", SurfaceEdit::SetElev { n: far.n, e: far.e, z: 1.0 }, "within 1 m"),
        ("RD_SURFDELPOLY", SurfaceEdit::DeleteInPolygon { poly: vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)] }, "at least 3"),
        ("RD_SURFPASTE", SurfaceEdit::Paste { surface: "Nope".to_owned() }, "not in the project"),
        ("RD_SURFSIMPLIFY", SurfaceEdit::Simplify { max_dz: -1.0, keep: None, region: None }, "0 or more"),
        ("RD_SURFFLAT", SurfaceEdit::MinimizeFlat { fill_gaps: Some(-1.0), swap_edges: false, flat_tris: false, flat_edges: false }, "above 0"),
        ("RD_SURFSMOOTH LAPLACE", SurfaceEdit::Smooth { iterations: 0, lambda: SMOOTH_LAMBDA }, "1 to 100"),
        ("RD_SURFSMOOTH NN GRID", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 0.0, dy: 5.0 }, region: None }, "above 0"),
        ("RD_SURFSMOOTH NN CENTROIDS", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: Some(vec![Point::new(0.0, 0.0)]) }, "at least 3"),
        ("RD_SURFADDPT", SurfaceEdit::AddPoint { n: mid.n, e: mid.e, z: f64::INFINITY }, "not a number"),
        ("RD_SURFDELPT", SurfaceEdit::DeletePoint { n: far.n, e: far.e }, "surface"),
        ("RD_SURFADDLINE", SurfaceEdit::AddLine { a: [far.n, far.e], b: [far.n + 1.0, far.e] }, "within"),
        ("RD_SURFDELLINE", SurfaceEdit::DeleteLine { n: far.n, e: far.e }, "surface"),
        ("RD_SURFDELLINE POLY", SurfaceEdit::DeleteLinesInPolygon { poly: vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)] }, "at least 3"),
        ("RD_SURFSWAP", SurfaceEdit::SwapEdge { n: far.n, e: far.e }, "surface"),
    ];
    for (command, edit, want) in bad {
        check_bad(t, label, &format!("{command} (bad input)"), base, edit, want, lookup);
    }
    Picks { c, tri, mid, r }
}

// ---- The hunt ----

#[test]
fn every_surface_edit_survives_save_load_rebuild_and_del() {
    let (base, store) = generated();
    let source = Source::Points(store);
    let fill = fill_of(&base);
    let lookup: SurfaceLookup = &|name: &str| if name.eq_ignore_ascii_case("Fill") { Some(fill.clone()) } else { None };
    let mut t = Tally::default();
    let picks = standard_edits(&mut t, "generated", &base, &source, lookup);
    let c = picks.c;
    let tri = picks.tri;
    let mid = picks.mid;
    let r = picks.r;

    // Breaklines: the four kinds on the points surface, along a line from
    // the central triangle into a neighbouring one (not an existing edge).
    let far = triangle_center(central_triangle(&base.tin, Point::new(mid.n + triangle_size(tri) * 4.0, mid.e)));
    let zmid = base.tin.elevation_at(mid).expect("the pick is on the surface");
    let zfar = base.tin.elevation_at(far).expect("the pick is on the surface");
    let line: Vec<[f64; 3]> = vec![[mid.n, mid.e, zmid + 1.0], [far.n, far.e, zfar + 1.0]];
    let plan: Vec<[f64; 3]> = line.iter().map(|q| [q[0], q[1], 0.0]).collect();
    let kinds = [
        ("RD_SURFBREAK STANDARD", Breakline::Standard(line.clone())),
        ("RD_SURFBREAK PROXIMITY", Breakline::Typed(TypedBreakline { kind: BreaklineKind::Proximity, points: plan.clone() })),
        ("RD_SURFBREAK WALL", Breakline::Typed(TypedBreakline { kind: BreaklineKind::Wall { height: 2.0, side: Side::Left }, points: line.clone() })),
        ("RD_SURFBREAK NONDESTRUCTIVE", Breakline::Typed(TypedBreakline { kind: BreaklineKind::NonDestructive, points: plan.clone() })),
    ];
    for (command, bl) in kinds {
        check_breakline(&mut t, "generated", command, &base, bl, &source, lookup);
    }
    check_bad_breakline(&mut t, "generated", "RD_SURFBREAK (bad input)", &base, Breakline::Standard(vec![[c.n, c.e, 1.0]]), "at least 2", &source);

    // Boundaries: outer, hide, show, and deleting each.
    let outline = base.tin.boundary().into_iter().max_by_key(|l| l.len());
    if let Some(outline) = outline {
        let b = Boundary::new("Out", BoundaryKind::Outer, false, &outline).expect("an outline boundary");
        check_boundary(&mut t, "generated", "RD_SURFBOUNDARY OUTER", &base, &b, &source, lookup);
    } else {
        t.record("generated", "RD_SURFBOUNDARY OUTER", Verdict::Bad("the surface has no boundary".to_owned()));
    }
    let hide = Boundary::new("Hole", BoundaryKind::Hide, false, &square(mid, r)).expect("a hide boundary");
    check_boundary(&mut t, "generated", "RD_SURFBOUNDARY HIDE", &base, &hide, &source, lookup);
    let mut hidden = base.clone();
    hidden.finish_with(vec![hide], vec![], lookup).expect("the hide applies");
    let show = Boundary::new("Show", BoundaryKind::Show, false, &square(mid, r / 2.0)).expect("a show boundary");
    check_boundary(&mut t, "generated", "RD_SURFBOUNDARY SHOW", &hidden, &show, &source, lookup);
    check_bad_boundary(&mut t, "generated", "RD_SURFBOUNDARY (bad input)", &base, lookup);

    // Region polygons: only the points inside may be simplified or have
    // natural-neighbour points added.
    region_edits(&mut t, "generated", &base, &source, lookup, mid, r);

    // Non-destructive boundaries: the polygon is cut into the triangles
    // instead of keeping or dropping whole ones.
    if let Some(outline) = base.tin.boundary().into_iter().max_by_key(|l| l.len()) {
        let b = Boundary::new("Out ND", BoundaryKind::Outer, true, &outline).expect("an outline boundary");
        check_boundary(&mut t, "generated", "RD_SURFBOUNDARY OUTER NONDESTRUCTIVE", &base, &b, &source, lookup);
    }
    let hide_nd = Boundary::new("Hole ND", BoundaryKind::Hide, true, &square(mid, r)).expect("a hide boundary");
    check_boundary(&mut t, "generated", "RD_SURFBOUNDARY HIDE NONDESTRUCTIVE", &base, &hide_nd, &source, lookup);
    let mut hidden_nd = base.clone();
    hidden_nd.finish_with(vec![hide_nd], vec![], lookup).expect("the hide applies");
    let show_nd = Boundary::new("Show ND", BoundaryKind::Show, true, &square(mid, r / 2.0)).expect("a show boundary");
    check_boundary(&mut t, "generated", "RD_SURFBOUNDARY SHOW NONDESTRUCTIVE", &hidden_nd, &show_nd, &source, lookup);

    t.finish("surface edits, generated surface");
}

#[test]
fn every_surface_edit_works_on_the_real_landxml_surface() {
    let Some(raw) = real() else {
        println!("real surface: no LandXML file on this machine, skipped");
        return;
    };
    let mut t = Tally::default();
    let source = Source::Tin;
    let lookup: SurfaceLookup = &|_name: &str| None;
    // The outer boundary along the surface's own outline: the check also
    // leaves the copy of the TIN that later edits are deleted back to.
    let Some(outline) = raw.tin.boundary().into_iter().max_by_key(|l| l.len()) else {
        println!("real surface: no boundary loop, skipped");
        return;
    };
    let outer = Boundary::new("Outline", BoundaryKind::Outer, false, &outline).expect("an outline boundary");
    check_boundary(&mut t, "real", "RD_SURFBOUNDARY OUTER", &raw, &outer, &source, lookup);
    let base = anchor(raw);
    let fill = fill_of(&base);
    let lookup: SurfaceLookup = &|name: &str| if name.eq_ignore_ascii_case("Fill") { Some(fill.clone()) } else { None };
    let c = bbox_center(&base.tin);
    let tri = central_triangle(&base.tin, c);
    let mid = triangle_center(tri);
    let v0 = Point::new(tri[0][0], tri[0][1]);
    let v1 = Point::new(tri[1][0], tri[1][1]);
    let (a_end, b_end) = add_line_pair(&base.tin).expect("a line Add Line inserts near the centre");
    let nearest = base.tin.vertices.iter().map(|v| Point::new(v[0], v[1]).distance(mid)).fold(f64::INFINITY, f64::min);
    let r = (nearest * 1.5).min(bbox_size(&base.tin) * 0.35).max(1.0);

    let edits: [(&str, SurfaceEdit); 15] = [
        ("RD_SURFRAISE", SurfaceEdit::Raise { dz: 0.5 }),
        ("RD_SURFPTELEV", SurfaceEdit::SetElev { n: v0.n, e: v0.e, z: tri[0][2] + 2.0 }),
        ("RD_SURFDELPOLY", SurfaceEdit::DeleteInPolygon { poly: square(mid, r) }),
        ("RD_SURFPASTE", SurfaceEdit::Paste { surface: "Fill".to_owned() }),
        ("RD_SURFSIMPLIFY", SurfaceEdit::Simplify { max_dz: 0.1, keep: Some(95.0), region: None }),
        ("RD_SURFFLAT", SurfaceEdit::MinimizeFlat { fill_gaps: Some(1.0), swap_edges: true, flat_tris: true, flat_edges: true }),
        ("RD_SURFSMOOTH LAPLACE", SurfaceEdit::Smooth { iterations: 1, lambda: SMOOTH_LAMBDA }),
        ("RD_SURFSMOOTH NN GRID", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 5.0, dy: 5.0 }, region: None }),
        ("RD_SURFSMOOTH NN CENTROIDS", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: None }),
        ("RD_SURFADDPT", SurfaceEdit::AddPoint { n: mid.n, e: mid.e, z: base.tin.elevation_at(mid).expect("the pick is on the surface") + 1.0 }),
        ("RD_SURFDELPT", SurfaceEdit::DeletePoint { n: v1.n, e: v1.e }),
        ("RD_SURFADDLINE", SurfaceEdit::AddLine { a: [a_end.n, a_end.e], b: [b_end.n, b_end.e] }),
        ("RD_SURFDELLINE", SurfaceEdit::DeleteLine { n: mid.n, e: mid.e }),
        ("RD_SURFDELLINE POLY", SurfaceEdit::DeleteLinesInPolygon { poly: square(mid, r) }),
        ("RD_SURFSWAP", SurfaceEdit::SwapEdge { n: mid.n, e: mid.e }),
    ];
    for (command, edit) in edits {
        check_edit(&mut t, "real", command, &base, edit, &source, lookup);
    }
    // An imported TIN has no breaklines (RD_SURFBREAK refuses them).
    t.record("real", "RD_SURFBREAK STANDARD", Verdict::Refused("the surface isn't made from points; breaklines can only be added to those".to_owned()));

    // The same clearly bad inputs as on the generated surface.
    let far = Point::new(c.n + 5000.0, c.e + 5000.0);
    let bad: [(&str, SurfaceEdit, &str); 15] = [
        ("RD_SURFRAISE", SurfaceEdit::Raise { dz: f64::NAN }, "not a number"),
        ("RD_SURFPTELEV", SurfaceEdit::SetElev { n: far.n, e: far.e, z: 1.0 }, "within 1 m"),
        ("RD_SURFDELPOLY", SurfaceEdit::DeleteInPolygon { poly: vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)] }, "at least 3"),
        ("RD_SURFPASTE", SurfaceEdit::Paste { surface: "Nope".to_owned() }, "not in the project"),
        ("RD_SURFSIMPLIFY", SurfaceEdit::Simplify { max_dz: -1.0, keep: None, region: None }, "0 or more"),
        ("RD_SURFFLAT", SurfaceEdit::MinimizeFlat { fill_gaps: Some(-1.0), swap_edges: false, flat_tris: false, flat_edges: false }, "above 0"),
        ("RD_SURFSMOOTH LAPLACE", SurfaceEdit::Smooth { iterations: 0, lambda: SMOOTH_LAMBDA }, "1 to 100"),
        ("RD_SURFSMOOTH NN GRID", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 0.0, dy: 5.0 }, region: None }, "above 0"),
        ("RD_SURFSMOOTH NN CENTROIDS", SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: Some(vec![Point::new(0.0, 0.0)]) }, "at least 3"),
        ("RD_SURFADDPT", SurfaceEdit::AddPoint { n: mid.n, e: mid.e, z: f64::INFINITY }, "not a number"),
        ("RD_SURFDELPT", SurfaceEdit::DeletePoint { n: far.n, e: far.e }, "surface"),
        ("RD_SURFADDLINE", SurfaceEdit::AddLine { a: [far.n, far.e], b: [far.n + 1.0, far.e] }, "within"),
        ("RD_SURFDELLINE", SurfaceEdit::DeleteLine { n: far.n, e: far.e }, "surface"),
        ("RD_SURFDELLINE POLY", SurfaceEdit::DeleteLinesInPolygon { poly: vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)] }, "at least 3"),
        ("RD_SURFSWAP", SurfaceEdit::SwapEdge { n: far.n, e: far.e }, "surface"),
    ];
    for (command, edit, want) in bad {
        check_bad(&mut t, "real", &format!("{command} (bad input)"), &base, edit, want, lookup);
    }
    check_bad_boundary(&mut t, "real", "RD_SURFBOUNDARY (bad input)", &base, lookup);

    let hide = Boundary::new("Hole", BoundaryKind::Hide, false, &square(mid, r)).expect("a hide boundary");
    check_boundary(&mut t, "real", "RD_SURFBOUNDARY HIDE", &base, &hide, &source, lookup);
    let mut hidden = base.clone();
    hidden.finish_with(vec![hide], vec![], lookup).expect("the hide applies");
    let show = Boundary::new("Show", BoundaryKind::Show, false, &square(mid, r / 2.0)).expect("a show boundary");
    check_boundary(&mut t, "real", "RD_SURFBOUNDARY SHOW", &hidden, &show, &source, lookup);

    t.finish("surface edits, real LandXML surface");
}

#[test]
fn every_surface_edit_works_on_corridor_grading_dem_and_volume_surfaces() {
    let mut t = Tally::default();
    for (label, (base, source)) in [
        ("dem", dem_surface()),
        ("corridor", corridor_surface()),
        ("grading", grading_surface()),
        ("volume", grid_volume_surface()),
    ] {
        let fill = fill_of(&base);
        let lookup: SurfaceLookup = &|name: &str| if name.eq_ignore_ascii_case("Fill") { Some(fill.clone()) } else { None };
        let picks = standard_edits(&mut t, label, &base, &source, lookup);
        region_edits(&mut t, label, &base, &source, lookup, picks.mid, picks.r);
        // Breaklines are for points surfaces only.
        t.record(label, "RD_SURFBREAK STANDARD", Verdict::Refused("the surface isn't made from points; breaklines can only be added to those".to_owned()));
        check_bad_boundary(&mut t, label, "RD_SURFBOUNDARY (bad input)", &base, lookup);
        let hide = Boundary::new("Hole", BoundaryKind::Hide, false, &square(picks.mid, picks.r)).expect("a hide boundary");
        check_boundary(&mut t, label, "RD_SURFBOUNDARY HIDE", &base, &hide, &source, lookup);
        let hide_nd = Boundary::new("Hole ND", BoundaryKind::Hide, true, &square(picks.mid, picks.r)).expect("a hide boundary");
        check_boundary(&mut t, label, "RD_SURFBOUNDARY HIDE NONDESTRUCTIVE", &base, &hide_nd, &source, lookup);
    }
    t.finish("surface edits, corridor, grading, DEM and volume surfaces");
}

/// A volume surface's rebuild samples its sources again: raise the
/// comparison TIN by 1 m and every rebuilt node is 1 m higher, where
/// reusing the stored grid would leave it unchanged.
#[test]
fn a_volume_surface_rebuild_samples_its_sources_again() {
    let (base, source) = grid_volume_surface();
    let Source::Volume { base: b, comparison: c } = &source else { unreachable!() };
    let raised = Tin { vertices: c.vertices.iter().map(|v| [v[0], v[1], v[2] + 1.0]).collect(), ..c.clone() };
    let moved = Source::Volume { base: b.clone(), comparison: raised };
    let rebuilt = source_tin(&base, &moved).expect("the raised sources sample");
    if rebuilt.vertices.len() != base.tin.vertices.len() || rebuilt.triangles != base.tin.triangles {
        panic!("raising a source changed the volume TIN's shape: {} -> {} nodes", base.tin.vertices.len(), rebuilt.vertices.len());
    }
    for (i, (a, z)) in rebuilt.vertices.iter().zip(&base.tin.vertices).enumerate() {
        if (a[2] - (z[2] + 1.0)).abs() > 1e-6 {
            panic!("vertex {} of the resampled volume is {} m higher, not 1 m", i + 1, a[2] - z[2]);
        }
    }
    println!("volume\tre-sampling\tapplied\tthe comparison raised 1 m raises every volume node 1 m ({} nodes, {} triangles)", rebuilt.vertices.len(), rebuilt.triangles.len());
}

// ---- Breaklines ----

/// Add `bl` to the points surface's definition, rebuild, and check save,
/// load, rebuild and deleting it (the TIN without it).
fn check_breakline(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, bl: Breakline, source: &Source, lookup: SurfaceLookup) {
    let v = catch_unwind(AssertUnwindSafe(|| {
        let Source::Points(store) = source else {
            return Verdict::Refused("the surface isn't made from points; breaklines can only be added to those".to_owned());
        };
        let Definition::Points { groups, mut breaklines, contours, objects, max_length, max_angle } = base.definition.clone() else {
            return Verdict::Refused("the surface isn't made from points; breaklines can only be added to those".to_owned());
        };
        let without = breaklines.len();
        breaklines.push(bl);
        let with = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let mut s = SurfaceData { definition: with, ..base.clone() };
        match SurfaceData::build(&s.name, s.definition.clone(), store) {
            Ok((n, _, _)) => s = n,
            Err(e) => return Verdict::Refused(e.to_string()),
        }
        if let Err(e) = s.finish_with(base.boundaries.clone(), base.edits.clone(), lookup) {
            return Verdict::Bad(format!("the rebuild with the breakline fails: {e}"));
        }
        if let Err(e) = s.tin.check() {
            return Verdict::Bad(format!("bad TIN after the breakline: {e}"));
        }
        let loaded = match save_load(&s) {
            Ok(l) => l,
            Err(e) => return Verdict::Bad(e),
        };
        if let Err(e) = same_tin(&loaded.tin, &s.tin, "after save and load") {
            return Verdict::Bad(e);
        }
        match rebuild(&loaded, &loaded.edits, source, lookup) {
            Ok(t) => {
                if let Err(e) = same_tin(&t, &s.tin, "after save, load and rebuild") {
                    return Verdict::Bad(e);
                }
            }
            Err(e) => return Verdict::Bad(format!("rebuild: {e}")),
        }
        // DEL= of the breakline: the definition without it, rebuilt.
        let Definition::Points { groups, mut breaklines, contours, objects, max_length, max_angle } = s.definition.clone() else { unreachable!() };
        breaklines.remove(without);
        let without_def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let mut back = SurfaceData { definition: without_def, ..s.clone() };
        match SurfaceData::build(&back.name, back.definition.clone(), store) {
            Ok((n, _, _)) => back = n,
            Err(e) => return Verdict::Bad(format!("rebuild without the breakline: {e}")),
        }
        if let Err(e) = back.finish_with(base.boundaries.clone(), base.edits.clone(), lookup) {
            return Verdict::Bad(format!("rebuild without the breakline: {e}"));
        }
        if let Err(e) = same_tin(&back.tin, &base.tin, "with the breakline deleted (DEL=)") {
            return Verdict::Bad(e);
        }
        let changed = if s.tin == base.tin { "unchanged" } else { "changed" };
        Verdict::Applied(format!("{changed}; {} -> {} points, {} -> {} triangles", base.tin.vertices.len(), s.tin.vertices.len(), base.tin.triangles.len(), s.tin.triangles.len()))
    }))
    .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}

/// A breakline with one vertex must be refused, clearly.
fn check_bad_breakline(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, bl: Breakline, want: &str, source: &Source) {
    let v = catch_unwind(AssertUnwindSafe(|| {
        let Source::Points(store) = source else {
            return Verdict::Refused("the surface isn't made from points".to_owned());
        };
        let Definition::Points { groups, mut breaklines, contours, objects, max_length, max_angle } = base.definition.clone() else {
            return Verdict::Refused("the surface isn't made from points".to_owned());
        };
        breaklines.push(bl);
        let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        match SurfaceData::build(&base.name, def, store) {
            Ok(_) => Verdict::Bad(format!("accepted a bad breakline (it must say '{want}')")),
            Err(e) => {
                let m = e.to_string();
                if m.contains(want) && clear(&m) { Verdict::Refused(m) } else { Verdict::Bad(format!("refused without saying '{want}', clearly: {m}")) }
            }
        }
    }))
    .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}

// ---- Boundaries ----

/// Apply `b` as an extra boundary, check save/load/rebuild and deleting it.
fn check_boundary(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, b: &Boundary, source: &Source, lookup: SurfaceLookup) {
    let v = catch_unwind(AssertUnwindSafe(|| {
        let mut boundaries = base.boundaries.clone();
        boundaries.push(b.clone());
        // As the command does: rebuild the surface's data, then apply every
        // boundary (and edit) to it, so a show boundary can re-show what an
        // earlier hide took away.
        let s = match rebuild_full(base, &boundaries, &base.edits, source, lookup) {
            Ok(n) => n,
            Err(m) => return if clear(&m) { Verdict::Refused(m) } else { Verdict::Bad(format!("refused with an unclear message: {m:?}")) },
        };
        if let Err(e) = s.tin.check() {
            return Verdict::Bad(format!("bad TIN after the boundary: {e}"));
        }
        let loaded = match save_load(&s) {
            Ok(l) => l,
            Err(e) => return Verdict::Bad(e),
        };
        if let Err(e) = same_tin(&loaded.tin, &s.tin, "after save and load") {
            return Verdict::Bad(e);
        }
        match rebuild(&loaded, &loaded.edits, source, lookup) {
            Ok(t) => {
                if let Err(e) = same_tin(&t, &s.tin, "after save, load and rebuild") {
                    return Verdict::Bad(e);
                }
            }
            Err(e) => return Verdict::Bad(format!("rebuild: {e}")),
        }
        match rebuild(base, &base.edits, source, lookup) {
            Ok(t) => {
                if let Err(e) = same_tin(&t, &base.tin, "with the boundary deleted (DEL=)") {
                    return Verdict::Bad(e);
                }
            }
            Err(e) => return Verdict::Bad(format!("rebuild without the boundary: {e}")),
        }
        let changed = if s.tin == base.tin { "unchanged" } else { "changed" };
        Verdict::Applied(format!("{changed}; {} -> {} points, {} -> {} triangles", base.tin.vertices.len(), s.tin.vertices.len(), base.tin.triangles.len(), s.tin.triangles.len()))
    }))
    .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}

/// A boundary with two points is refused before it touches a surface.
fn check_bad_boundary(t: &mut Tally, surface: &str, command: &str, base: &SurfaceData, lookup: SurfaceLookup) {
    let v = catch_unwind(AssertUnwindSafe(|| {
        match Boundary::new("Bad", BoundaryKind::Outer, false, &[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]) {
            Ok(_) => Verdict::Bad("accepted a 2-point boundary".to_owned()),
            Err(e) => {
                let m = e.to_string();
                if !m.contains("at least 3") || !clear(&m) {
                    return Verdict::Bad(format!("refused without saying 'at least 3', clearly: {m}"));
                }
                // A boundary entirely off the surface leaves nothing.
                let far = vec![Point::new(1e7, 1e7), Point::new(1e7 + 10.0, 1e7), Point::new(1e7, 1e7 + 10.0)];
                match Boundary::new("Off", BoundaryKind::Outer, false, &far) {
                    Ok(b) => {
                        let mut s = base.clone();
                        match s.finish_with(vec![b], base.edits.clone(), lookup) {
                            Ok(_) => Verdict::Bad("accepted a boundary off the surface".to_owned()),
                            Err(e2) if e2.to_string().contains("No triangles") && clear(&e2.to_string()) => Verdict::Refused(format!("{m}; off the surface: {e2}")),
                            Err(e2) => Verdict::Bad(format!("refused off the surface without saying why, clearly: {e2}")),
                        }
                    }
                    Err(e2) => Verdict::Bad(format!("an off-surface boundary could not be made: {e2}")),
                }
            }
        }
    }))
    .unwrap_or_else(|p| Verdict::Bad(format!("panic: {}", payload(p.as_ref()))));
    t.record(surface, command, v);
}
