// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunts 3, 4 and 5: does every real PKT that imports survive a
//! corridor?
//!
//! Each PKT in `Example Files/Subassemblies.zip` is imported, placed as the
//! only piece of a one-piece assembly with its defaults, and built through a
//! corridor. Bug hunt 3 (#1795) ran a straight 100 m road, single and
//! mirrored, with no slots. Bug hunt 4 (#1799) added the three cases it did
//! not cover: the same runs through the project's JSON copies
//! (`Project::corridor_inputs(...).build(...)`, compared with the in-memory
//! sections), a curved alignment with spirals and a grade, and the generic
//! target slots filled with an offset line. Bug hunt 5 (#1809) added four
//! more: two regions with different assemblies, superelevation on the
//! curved road, elevation and surface target slots, and a 5 km corridor.
//!
//! Every file is listed by outcome: built, refused with a clear message,
//! panic, NaN, or a nonsense section (points far off, no links). The run's
//! report is `docs/pkt-corridor-hunt.md`; the archive is not committed, so
//! the tests return when it is absent.
//!
//! Run one alone to see its table: `cargo test -p civil_engine --lib
//! pkt::corridor_check -- --nocapture`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use super::{import_pkt_bytes, zip::Zip, PCodeLibrary};
use crate::alignment::build::{from_pis, Pi};
use crate::alignment::{Alignment, AlignmentData, Side};
use crate::corridor::{build, build_slotted, section_at, Assembly, CorridorData, CorridorSection, GroundAt, Placed, Region, SlottedAssembly, SlotLines, Targets};
use crate::corridor_inputs::ground_of;
use crate::corridor_slots::{SlotLine, SlotMap, SlotRange};
use crate::profile::{Profile, ProfileData, Pvi, Source};
use crate::project::Project;
use crate::section::SampleLine;
use crate::subassembly::{AssemblyFile, Piece, SlotUse, TargetKind, ASSEMBLY_VERSION};
use crate::superelevation::{CurveSuper, SuperelevationSettings};
use crate::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use crate::test_support::TempDir;
use crate::Point;

/// A point this far from the centreline is nonsense for any road section.
const FAR: f64 = 10_000.0;

/// The offset of the target line the slot case (c) steers points to.
const TARGET_OFFSET: f64 = 4.0;

/// The archive's bytes and the names of its PKTs, sorted, or `None` when the
/// archive is not on this machine.
fn archive_files() -> Option<(Vec<u8>, Vec<String>)> {
    // `CIVIL_PKT_ARCHIVE` when set, as `pkt.rs`'s corpus tests read it: a
    // checkout that does not sit beside the example files (a worktree)
    // skipped every test of this file without a word (night hunt 6).
    let path = std::env::var_os("CIVIL_PKT_ARCHIVE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Example Files/Subassemblies.zip"));
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).expect("the archive reads");
    let mut names: Vec<String> = Zip::new(&bytes)
        .expect("the archive is a ZIP")
        .names()
        .filter(|n| n.to_lowercase().ends_with(".pkt"))
        .map(str::to_owned)
        .collect();
    names.sort();
    assert_eq!(names.len(), 61, "the archive holds 61 PKT files");
    Some((bytes, names))
}

/// A file's name without its folder and `.pkt` extension.
fn stem(name: &str) -> String {
    Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A straight 100 m alignment, as the project saves it.
fn road_data() -> AlignmentData {
    let g = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).expect("a straight line");
    AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }
}

/// The straight alignment, built.
fn road() -> Alignment {
    Alignment::new(&road_data()).expect("a valid alignment")
}

/// A 90° right-hand curve with 20 m spirals beside an 80 m radius, between
/// two 200 m tangents (about 365 m long).
fn curved_road() -> Alignment {
    let pis = [
        Pi::new(Point::new(0.0, 0.0), None),
        Pi { point: Point::new(200.0, 0.0), radius: Some(80.0), spiral_in: 20.0, spiral_out: 20.0, ..Pi::default() },
        Pi::new(Point::new(200.0, 200.0), None),
    ];
    let g = from_pis(&pis).expect("a curve that fits its tangents");
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).expect("a valid alignment")
}

/// A flat profile at 100 m.
fn profile() -> ProfileData {
    ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None }
}

/// A 4 % grade from 100 m at station 0, long enough for the curved road.
fn graded_profile() -> ProfileData {
    ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(500.0, 120.0)], gaps: vec![], offset_of: None, superimposed_of: None }
}

/// A straight line 5 m before the alignment and 5 m past its end, parallel
/// to it at `e` (an offset line for the slot case (c)).
fn offset_line(name: &str, e: f64) -> Alignment {
    let pis = [Pi::new(Point::new(-5.0, e), None), Pi::new(Point::new(105.0, e), None)];
    let g = from_pis(&pis).expect("a straight offset line");
    Alignment::new(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).expect("a valid alignment")
}

/// A flat TIN at `z`, far wider than any daylight search, so the project
/// path and the in-memory closure give the same ground.
fn flat_ground(name: &str, z: f64) -> SurfaceData {
    let w = 50_000.0;
    SurfaceData {
        name: name.into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: Tin { vertices: vec![[-w, -w, z], [w, -w, z], [w, w, z], [-w, w, z]], triangles: vec![[0, 1, 2], [0, 2, 3]] },
    }
}

fn corridor_data(assembly: &str) -> CorridorData {
    CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: assembly.into(),
        surface: Some("EG".into()),
        start: None,
        end: None,
        frequency: 20.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    }
}

/// What happened to one file in one placement.
#[derive(Debug)]
enum Outcome {
    Built { sections: usize, points: usize, links: usize, widest: f64, highest: f64 },
    Refused(String),
    /// Nothing to check for this file in this case.
    Skipped(String),
    Panic(String),
    Bad(Vec<String>),
}

fn payload_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic with no message".to_owned()
    }
}

/// The section counts and every problem found in one build.
struct Checked {
    sections: usize,
    points: usize,
    links: usize,
    widest: f64,
    highest: f64,
    bad: Vec<String>,
}

/// The assembly points a mirrored pair need not place on both sides: those
/// whose placement condition reads the side (`side == left`) or a target's
/// offset (signed: negative left of the baseline, so `Edge.OFFSET < 0` is
/// one answer on the left and another on the right), and the points
/// started from them.
///
/// Night hunt 6 (2026-11-23): `R7_Monolithic_150_LOG_OFFSET_WCG_Right` runs
/// `[LOG_OFF.OFFSET<0]`, and on its False way `[side=left]` jumps back to
/// the True step, so Civil 3D makes its `P10` on every left copy and on a
/// right copy only where the target lies left of the baseline. With a
/// target 4 m out on each side the left copy has `P10` and the right has
/// not: the file's own asymmetry, not a mirror fault. Every other point of
/// such a piece is still held to its partner.
fn one_sided(resolved: &Assembly) -> std::collections::HashSet<&str> {
    let reads_side = |text: &str| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).any(|word| word == "side");
    let mut out = std::collections::HashSet::new();
    for component in &resolved.components {
        for p in &component.points {
            let own = p.when.as_ref().is_some_and(|w| reads_side(&w.text) || !w.targets.is_empty());
            // A component's points are in placing order: a start comes first.
            if own || p.from.as_deref().is_some_and(|from| out.contains(from)) {
                out.insert(p.name.as_str());
            }
        }
    }
    out
}

/// Check one build's sections: finite, close, linked, mirrored when asked,
/// at the profile's grade when `expected` is given, and on the target line
/// when `steered` is given (the points of `uses`, at that offset).
fn check_sections(
    sections: &[CorridorSection],
    resolved: &Assembly,
    mirror: bool,
    expected: Option<&dyn Fn(f64) -> f64>,
    steered: Option<(&[SlotUse], f64)>,
) -> Checked {
    let wanted_links: usize = resolved.components.iter().map(|c| c.links.len()).sum();
    let mut c = Checked { sections: sections.len(), points: 0, links: 0, widest: 0.0, highest: 0.0, bad: Vec::new() };
    let mut steered_checked = 0usize;
    let one_sided = one_sided(resolved);
    for s in sections {
        c.points += s.placed.points.len();
        c.links += s.placed.links.len();
        if !s.grade.is_finite() {
            c.bad.push(format!("station {}: grade {}", s.station, s.grade));
        }
        for (n, x, y) in &s.placed.points {
            let (x, y) = (*x, *y);
            if !x.is_finite() || !y.is_finite() {
                c.bad.push(format!("station {}: point {n} at ({x}, {y})", s.station));
            } else if x.abs() > FAR || y.abs() > FAR {
                c.bad.push(format!("station {}: point {n} far off at ({x}, {y})", s.station));
            }
            if x.is_finite() {
                c.widest = c.widest.max(x.abs());
            }
            if y.is_finite() {
                c.highest = c.highest.max(y.abs());
            }
        }
        for &(p, z) in &s.world {
            if !p.n.is_finite() || !p.e.is_finite() || !z.is_finite() {
                c.bad.push(format!("station {}: world point ({}, {}) at {z}", s.station, p.n, p.e));
            }
        }
        if wanted_links > 0 && s.placed.links.is_empty() && !s.placed.points.is_empty() {
            c.bad.push(format!("station {}: no links", s.station));
        }
        if mirror {
            // A mirrored pair is one piece reflected about the centreline:
            // every point has its partner at (-x, y).
            let pts: Vec<(f64, f64)> = s.placed.points.iter().map(|p| (p.1, p.2)).collect();
            for (n, x, y) in &s.placed.points {
                let (x, y) = (*x, *y);
                // Not a point whose placement condition asks which side it
                // is on (see `one_sided`).
                if one_sided.contains(n.as_str()) {
                    continue;
                }
                // A point at x = 0 pairs with itself; any other needs one
                // point at (-x, y).
                let found = pts.iter().filter(|&&(o, p)| (o + x).abs() <= 1e-6 && (p - y).abs() <= 1e-6).count();
                if found < 1 {
                    c.bad.push(format!("station {}: ({x:.3}, {y:.3}) has no mirror partner", s.station));
                }
            }
        }
        if let Some(e) = expected {
            let want = e(s.station);
            if (s.grade - want).abs() > 1e-6 {
                c.bad.push(format!("station {}: grade {} but the profile gives {want}", s.station, s.grade));
            }
        }
        if let Some((uses, offset)) = steered {
            for u in uses {
                if let Some((x, _)) = s.placed.get(&u.point) {
                    steered_checked += 1;
                    if (x.abs() - offset).abs() > 1e-6 {
                        c.bad.push(format!(
                            "station {}: point '{}' at offset {x}, not on the {offset} m target line",
                            s.station, u.point
                        ));
                    }
                }
            }
        }
    }
    if let Some((uses, _)) = steered {
        // A point may be absent at some stations (for example where its
        // component has no geometry), but if no steered point is found in
        // any section the slot check passed without checking anything.
        if !uses.is_empty() && steered_checked == 0 {
            let names: Vec<&str> = uses.iter().map(|u| u.point.as_str()).collect();
            c.bad.push(format!(
                "offset slots are mapped but none of their points ({}) is placed in any of {} sections",
                names.join(", "),
                sections.len()
            ));
        }
    }
    c.bad.dedup();
    c
}

/// Turn a build's sections into an outcome.
fn outcome_from(
    resolved: &Assembly,
    sections: &[CorridorSection],
    mirror: bool,
    expected: Option<&dyn Fn(f64) -> f64>,
    steered: Option<(&[SlotUse], f64)>,
) -> Outcome {
    if sections.is_empty() {
        return Outcome::Bad(vec!["no sections".to_owned()]);
    }
    let c = check_sections(sections, resolved, mirror, expected, steered);
    if c.bad.is_empty() {
        Outcome::Built { sections: c.sections, points: c.points, links: c.links, widest: c.widest, highest: c.highest }
    } else {
        Outcome::Bad(c.bad)
    }
}

/// Night hunt 6: the mirror check exempts only the points a side-reading
/// condition decides; a point with a side-blind condition, or none, still
/// needs its partner.
#[test]
fn the_mirror_check_exempts_only_side_reading_conditions() {
    use crate::corridor::{Component, ComponentPoint, Condition};
    let point = |name: &str, from: Option<&str>, when: Option<&str>, targets: &[(&str, &str)]| ComponentPoint {
        when: when.map(|text| Condition {
            text: text.to_owned(),
            params: Vec::new(),
            points: Vec::new(),
            targets: targets.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect(),
            found: Vec::new(),
        }),
        from: from.map(str::to_owned),
        ..serde_json::from_value(serde_json::json!({"name": name, "rule": {"type": "DeltaXY", "dx": 1.0, "dy": 0.0}})).expect("a component point")
    };
    let component: Component = serde_json::from_value(serde_json::json!({"name": "C", "side": "Left", "points": []})).expect("a component");
    let assembly = Assembly {
        name: "A".to_owned(),
        components: vec![Component {
            points: vec![
                point("Plain", None, None, &[]),
                point("Blind", None, Some("inside > 0 and P1.Y > AP1.Y"), &[]),
                point("Sided", None, Some("X1 < 0 or side == left"), &[]),
                point("Hung", Some("Sided"), None, &[]),
                point("Target", None, Some("Edge.OFFSET < 0"), &[("Edge", "Target")]),
            ],
            ..component
        }],
    };
    let mut names: Vec<&str> = one_sided(&assembly).into_iter().collect();
    names.sort_unstable();
    assert_eq!(names, ["Hung", "Sided", "Target"]);
    let section = |name: &str| CorridorSection {
        station: 0.0,
        grade: 0.0,
        placed: Placed { points: vec![(name.to_owned(), -4.0, 0.0)], ..Default::default() },
        world: Vec::new(),
        gap_before: false,
    };
    // The sided point alone on the left: accepted.
    let checked = check_sections(&[section("Sided")], &assembly, true, None, None);
    assert!(checked.bad.is_empty(), "{:?}", checked.bad);
    // Any other point alone on one side: still a fault.
    for lone in ["Plain", "Blind"] {
        let checked = check_sections(&[section(lone)], &assembly, true, None, None);
        assert_eq!(checked.bad.len(), 1, "{lone}: {:?}", checked.bad);
        assert!(checked.bad[0].contains("has no mirror partner"), "{:?}", checked.bad);
    }
}

#[test]
fn a_slot_check_that_finds_no_steered_point_fails() {
    let assembly = Assembly { name: "A".to_owned(), components: Vec::new() };
    let uses = [SlotUse {
        piece: 1,
        slot: "Width".to_owned(),
        mirrored: false,
        kind: TargetKind::Offset,
        point: "Absent".to_owned(),
        elevation: false,
    }];
    let section = |points: Vec<(String, f64, f64)>| CorridorSection {
        station: 0.0,
        grade: 0.0,
        placed: Placed { points, ..Default::default() },
        world: Vec::new(),
        gap_before: false,
    };

    let checked = check_sections(&[section(vec![("Other".to_owned(), TARGET_OFFSET, 0.0)])], &assembly, false, None, Some((&uses, TARGET_OFFSET)));
    assert!(checked.bad.iter().any(|m| m.contains("none of their points")), "{:?}", checked.bad);

    let checked = check_sections(&[section(vec![("Absent".to_owned(), TARGET_OFFSET, 0.0)])], &assembly, false, None, Some((&uses, TARGET_OFFSET)));
    assert!(checked.bad.is_empty(), "{:?}", checked.bad);
}

/// Import `pkt`, place it as a one-piece assembly (mirrored or not) and
/// build the corridor with `build`. The caller catches a panic so one bad
/// file does not stop the table.
fn try_one_on(
    name: &str,
    pkt: &[u8],
    mirror: bool,
    a: &Alignment,
    prof: &Profile,
    ground: Option<GroundAt<'_>>,
    expected: Option<&dyn Fn(f64) -> f64>,
) -> Outcome {
    let import = match import_pkt_bytes(name, name, pkt, &PCodeLibrary::default()) {
        Ok(i) => i,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let sub = import.subassembly;
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: "Road".to_owned(),
        pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror }],
    };
    let resolved = match file.resolve_slots(std::slice::from_ref(&sub), &PCodeLibrary::default()) {
        Ok((a, _)) => a,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    if let Err(e) = resolved.validate() {
        return Outcome::Refused(e.to_string());
    }
    let d = corridor_data("Road");
    let sections = match build(a, prof, std::slice::from_ref(&resolved), &d, ground, &Targets::default()) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    outcome_from(&resolved, &sections, mirror, expected, None)
}

/// Bug hunt 3's run: the straight road, in memory.
fn try_one(name: &str, pkt: &[u8], mirror: bool) -> Outcome {
    let a = road();
    let prof = match profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    try_one_on(name, pkt, mirror, &a, &prof, Some(&ground), None)
}

/// The message counts as clear when it names something and is not just the
/// error type's Display of an empty string.
fn clear(message: &str) -> bool {
    let m = message.trim();
    m.len() > 10 && !m.eq_ignore_ascii_case("error")
}

#[test]
fn every_real_pkt_builds_a_corridor_section() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    let mut failures = Vec::new();
    let mut built = 0usize;
    let mut refused = 0usize;
    for name in &names {
        let pkt = zip.read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stem = stem(name);
        for mirror in [false, true] {
            let outcome = match catch_unwind(AssertUnwindSafe(|| try_one(name, &pkt, mirror))) {
                Ok(o) => o,
                Err(p) => Outcome::Panic(payload_text(p.as_ref())),
            };
            let mode = if mirror { "mirror" } else { "single" };
            match &outcome {
                Outcome::Built { sections, points, links, widest, highest } => {
                    built += 1;
                    println!("{stem}\t{mode}\tbuilt\t{sections} sections, {points} points, {links} links, max offset {widest:.2} m, max rise {highest:.2} m");
                }
                Outcome::Refused(m) => {
                    refused += 1;
                    if !clear(m) {
                        failures.push(format!("{stem}\t{mode}\trefused with an unclear message: {m:?}"));
                    }
                    println!("{stem}\t{mode}\trefused\t{m}");
                }
                Outcome::Panic(m) => {
                    failures.push(format!("{stem}\t{mode}\tpanic: {m}"));
                    println!("{stem}\t{mode}\tPANIC\t{m}");
                }
                Outcome::Bad(items) => {
                    failures.push(format!("{stem}\t{mode}\tbad section: {}", items.join("; ")));
                    println!("{stem}\t{mode}\tBAD\t{}", items.join("; "));
                }
                Outcome::Skipped(m) => unreachable!("try_one never skips a file: {m}"),
            }
        }
    }
    println!("\n{} files x 2 placements: {built} built, {refused} refused, {} failed", names.len(), failures.len());
    assert!(failures.is_empty(), "{} of {} placements failed:\n{}", failures.len(), names.len() * 2, failures.join("\n"));
}

/// Differences between an in-memory build and the same build through the
/// project, within 1e-6 (JSON round-trips a float by up to a ULP).
fn differences(memory: &[CorridorSection], project: &[CorridorSection]) -> Vec<String> {
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-6;
    let mut out = Vec::new();
    if memory.len() != project.len() {
        out.push(format!("{} sections in memory, {} through the project", memory.len(), project.len()));
    }
    for (i, (m, p)) in memory.iter().zip(project).enumerate() {
        let at = format!("section {i} at station {}", m.station);
        if !near(m.station, p.station) || !near(m.grade, p.grade) || m.gap_before != p.gap_before {
            out.push(format!("{at}: station, grade or gap differs"));
        }
        if m.placed.points.len() != p.placed.points.len() {
            out.push(format!("{at}: {} points in memory, {} through the project", m.placed.points.len(), p.placed.points.len()));
        } else {
            for (a, b) in m.placed.points.iter().zip(&p.placed.points) {
                if a.0 != b.0 || !near(a.1, b.1) || !near(a.2, b.2) {
                    out.push(format!("{at}: point {} ({}, {}) vs {} ({}, {})", a.0, a.1, a.2, b.0, b.1, b.2));
                }
            }
        }
        if m.placed.links != p.placed.links {
            out.push(format!("{at}: links differ"));
        }
        if m.placed.link_codes != p.placed.link_codes || m.placed.below != p.placed.below {
            out.push(format!("{at}: link codes or below flags differ"));
        }
        if m.world.len() != p.world.len() {
            out.push(format!("{at}: {} world points in memory, {} through the project", m.world.len(), p.world.len()));
        } else {
            for ((a, az), (b, bz)) in m.world.iter().zip(&p.world) {
                if !near(a.n, b.n) || !near(a.e, b.e) || !near(*az, *bz) {
                    out.push(format!("{at}: world ({}, {}) at {az} vs ({}, {}) at {bz}", a.n, a.e, b.n, b.e));
                }
            }
        }
    }
    if out.len() > 12 {
        let more = out.len() - 12;
        out.truncate(12);
        out.push(format!("and {more} more differences"));
    }
    out
}

/// One placement through the project: save the subassembly and assembly copy
/// as JSON, load them back with `Project::corridor_inputs`, build, and
/// compare with the in-memory build (same flat ground on both sides).
#[allow(clippy::too_many_arguments)]
fn project_placement(
    p: &Project,
    lib: &Path,
    a: &Alignment,
    prof: &Profile,
    surf: &SurfaceData,
    sub_name: &str,
    source: &str,
    pkt: &[u8],
    mirror: bool,
) -> Result<String, String> {
    let import = import_pkt_bytes(source, sub_name, pkt, &PCodeLibrary::default()).map_err(|e| format!("import refused: {e}"))?;
    let sub = import.subassembly;
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: "Road".to_owned(),
        pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror }],
    };
    let (resolved, _) = file.resolve_slots(std::slice::from_ref(&sub), &PCodeLibrary::default()).map_err(|e| format!("the assembly refuses: {e}"))?;
    let d = corridor_data("Road");
    let ground = ground_of(surf);
    let memory = build(a, prof, std::slice::from_ref(&resolved), &d, Some(&ground), &Targets::default());
    sub.save(&lib.join(format!("{}.json", sub.name))).map_err(|e| format!("saving the subassembly: {e}"))?;
    file.save(&lib.join("assemblies").join("Road.json")).map_err(|e| format!("saving the assembly: {e}"))?;
    p.save_assembly_copy(lib, "Road").map_err(|e| format!("saving the project copy: {e}"))?;
    let inputs = p.corridor_inputs(&d, std::slice::from_ref(surf)).map_err(|e| format!("loading the corridor inputs: {e}"))?;
    let project = inputs.build(a, &d);
    match (memory, project) {
        (Ok(m), Ok(q)) => {
            let diffs = differences(&m, &q);
            if diffs.is_empty() {
                Ok(format!("{} sections", m.len()))
            } else {
                Err(diffs.join("; "))
            }
        }
        (Err(m), Err(q)) => Ok(format!("both refused: in memory '{m}'; through the project '{q}'")),
        (Ok(_), Err(q)) => Err(format!("built in memory, refused through the project: {q}")),
        (Err(m), Ok(_)) => Err(format!("refused in memory: {m}")),
    }
}

#[test]
fn every_real_pkt_builds_the_same_sections_through_the_project() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    let mut failures = Vec::new();
    let mut same = 0usize;
    let a = road();
    let prof = profile().profile().expect("the flat profile builds");
    let surf = flat_ground("EG", 99.0);
    for name in &names {
        let pkt = zip.read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stem = stem(name);
        let root = TempDir::new("pkt-project");
        let lib = root.path().join("lib");
        let p = Project::new("P", root.path().join("proj"));
        p.save_alignment(&road_data()).expect("the alignment saves");
        p.write_profile(&profile()).expect("the profile saves");
        for mirror in [false, true] {
            let mode = if mirror { "mirror" } else { "single" };
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                project_placement(&p, &lib, &a, &prof, &surf, &stem, name, &pkt, mirror)
            }));
            match outcome {
                Ok(Ok(text)) => {
                    same += 1;
                    println!("{stem}\t{mode}\tsame\t{text}");
                }
                Ok(Err(e)) => {
                    failures.push(format!("{stem}\t{mode}\tdiffers: {e}"));
                    println!("{stem}\t{mode}\tDIFFERS\t{e}");
                }
                Err(p) => {
                    let m = payload_text(p.as_ref());
                    failures.push(format!("{stem}\t{mode}\tpanic: {m}"));
                    println!("{stem}\t{mode}\tPANIC\t{m}");
                }
            }
        }
    }
    println!("\n{} files x 2 placements: {same} matched the in-memory build, {} failed", names.len(), failures.len());
    assert!(failures.is_empty(), "{} of {} placements failed:\n{}", failures.len(), names.len() * 2, failures.join("\n"));
}

#[test]
fn every_real_pkt_builds_a_curved_corridor_with_a_grade() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    let a = curved_road();
    let spirals = a.elements.iter().filter(|e| matches!(e, crate::alignment::Element::Spiral(_))).count();
    println!("curved road: {:.3} m, {} elements, {spirals} spirals", a.length, a.elements.len());
    let prof = graded_profile().profile().expect("the graded profile builds");
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let expected = |s: f64| 100.0 + 0.04 * s;
    let mut failures = Vec::new();
    let mut built = 0usize;
    let mut refused = 0usize;
    for name in &names {
        let pkt = zip.read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stem = stem(name);
        for mirror in [false, true] {
            let outcome = match catch_unwind(AssertUnwindSafe(|| {
                try_one_on(name, &pkt, mirror, &a, &prof, Some(&ground), Some(&expected))
            })) {
                Ok(o) => o,
                Err(p) => Outcome::Panic(payload_text(p.as_ref())),
            };
            let mode = if mirror { "mirror" } else { "single" };
            match &outcome {
                Outcome::Built { sections, points, links, widest, highest } => {
                    built += 1;
                    println!("{stem}\t{mode}\tbuilt\t{sections} sections, {points} points, {links} links, max offset {widest:.2} m, max rise {highest:.2} m");
                }
                Outcome::Refused(m) => {
                    refused += 1;
                    if !clear(m) {
                        failures.push(format!("{stem}\t{mode}\trefused with an unclear message: {m:?}"));
                    }
                    println!("{stem}\t{mode}\trefused\t{m}");
                }
                Outcome::Panic(m) => {
                    failures.push(format!("{stem}\t{mode}\tpanic: {m}"));
                    println!("{stem}\t{mode}\tPANIC\t{m}");
                }
                Outcome::Bad(items) => {
                    failures.push(format!("{stem}\t{mode}\tbad section: {}", items.join("; ")));
                    println!("{stem}\t{mode}\tBAD\t{}", items.join("; "));
                }
                Outcome::Skipped(m) => unreachable!("try_one_on never skips a file: {m}"),
            }
        }
    }
    println!("\n{} files x 2 placements: {built} built, {refused} refused, {} failed", names.len(), failures.len());
    assert!(failures.is_empty(), "{} of {} placements failed:\n{}", failures.len(), names.len() * 2, failures.join("\n"));
}

/// Import `pkt`, map every generic offset slot it uses to an offset line
/// (the piece's own slots to `right`, its mirrored copy's slots to `left`,
/// as the two sides of a road follow their own edges), and build through
/// `build_slotted`. A file with no offset slot has nothing to steer and is
/// skipped.
fn try_slots(name: &str, pkt: &[u8], mirror: bool, right: &Alignment, left: &Alignment) -> Outcome {
    let import = match import_pkt_bytes(name, name, pkt, &PCodeLibrary::default()) {
        Ok(i) => i,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let sub = import.subassembly;
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: "Road".to_owned(),
        pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror }],
    };
    let (resolved, uses) = match file.resolve_slots(std::slice::from_ref(&sub), &PCodeLibrary::default()) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let mut ranges: Vec<SlotRange> = Vec::new();
    let mut steered: Vec<SlotUse> = Vec::new();
    for u in &uses {
        if u.kind != TargetKind::Offset {
            continue;
        }
        if !steered.iter().any(|s| s.point == u.point && s.piece == u.piece && s.slot == u.slot && s.mirrored == u.mirrored) {
            steered.push(u.clone());
        }
        // One range per (piece, slot, mirrored copy): two points may share a
        // slot, and overlapping ranges are refused.
        if ranges.iter().any(|r| r.piece == u.piece && r.slot == u.slot && r.mirrored == u.mirrored) {
            continue;
        }
        ranges.push(SlotRange {
            piece: u.piece,
            slot: u.slot.clone(),
            mirrored: u.mirrored,
            start: 0.0,
            end: 100.0,
            line: SlotLine::Alignment { alignment: if u.mirrored { "EdgeL" } else { "EdgeR" }.to_owned() },
        });
    }
    if ranges.is_empty() {
        return Outcome::Skipped("no offset target slot".to_owned());
    }
    let a = road();
    let prof = match profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let mut lines = SlotLines::default();
    lines.alignment("EdgeR", right);
    lines.alignment("EdgeL", left);
    let d = CorridorData { slots: SlotMap { ranges }, ..corridor_data("Road") };
    let slotted = vec![SlottedAssembly { assembly: resolved, uses, overrides: Vec::new() }];
    let sections = match build_slotted(&a, &prof, &slotted, &d, Some(&ground), &Targets::default(), &lines) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    outcome_from(&slotted[0].assembly, &sections, mirror, None, Some((&steered, TARGET_OFFSET)))
}

#[test]
fn offset_target_slots_steer_every_real_pkt_point_that_uses_one() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    let right = offset_line("EdgeR", TARGET_OFFSET);
    let left = offset_line("EdgeL", -TARGET_OFFSET);
    let mut failures = Vec::new();
    let mut built = 0usize;
    let mut skipped = 0usize;
    let mut refused = 0usize;
    for name in &names {
        let pkt = zip.read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stem = stem(name);
        for mirror in [false, true] {
            let outcome = match catch_unwind(AssertUnwindSafe(|| try_slots(name, &pkt, mirror, &right, &left))) {
                Ok(o) => o,
                Err(p) => Outcome::Panic(payload_text(p.as_ref())),
            };
            let mode = if mirror { "mirror" } else { "single" };
            match &outcome {
                Outcome::Built { sections, points, links, widest, highest } => {
                    built += 1;
                    println!("{stem}\t{mode}\tbuilt\t{sections} sections, {points} points, {links} links, max offset {widest:.2} m, max rise {highest:.2} m");
                }
                Outcome::Skipped(m) => {
                    skipped += 1;
                    println!("{stem}\t{mode}\tn/a\t{m}");
                }
                Outcome::Refused(m) => {
                    refused += 1;
                    if !clear(m) {
                        failures.push(format!("{stem}\t{mode}\trefused with an unclear message: {m:?}"));
                    }
                    println!("{stem}\t{mode}\trefused\t{m}");
                }
                Outcome::Panic(m) => {
                    failures.push(format!("{stem}\t{mode}\tpanic: {m}"));
                    println!("{stem}\t{mode}\tPANIC\t{m}");
                }
                Outcome::Bad(items) => {
                    failures.push(format!("{stem}\t{mode}\tbad section: {}", items.join("; ")));
                    println!("{stem}\t{mode}\tBAD\t{}", items.join("; "));
                }
            }
        }
    }
    println!(
        "\n{} files x 2 placements: {built} built, {skipped} with no offset slot, {refused} refused, {} failed",
        names.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{} of {} placements failed:\n{}", failures.len(), names.len() * 2, failures.join("\n"));
}


// ---- Bug hunt 5 (#1809): two regions, superelevation, elevation and
// surface slots, and a 5 km corridor. ----

/// A straight 5 km alignment for the long-corridor case.
fn long_road() -> Alignment {
    let g = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(5000.0, 0.0), None)]).expect("a straight line");
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).expect("a valid alignment")
}

/// A flat profile at 100 m, long enough for the 5 km road.
fn long_profile() -> ProfileData {
    ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(5000.0, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None }
}

/// A 2 % grade from 100 m at station 0, for the elevation slots.
fn height_profile() -> ProfileData {
    ProfileData { name: "FG2".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(5000.0, 200.0)], gaps: vec![], offset_of: None, superimposed_of: None }
}

/// The hand superelevation table of case (b): a right-hand curve with its
/// eight critical stations on the curved road, 20 m apart.
fn super_curve() -> CurveSuper {
    CurveSuper {
        start: 100.0,
        end: 300.0,
        side: Side::Right,
        radius: 80.0,
        e_design: 6.0,
        begin_normal_crown: 120.0,
        level_crown: 140.0,
        reverse_crown: 160.0,
        begin_full_super: 180.0,
        end_full_super: 220.0,
        reverse_crown_out: 240.0,
        level_crown_out: 260.0,
        end_normal_crown: 280.0,
        direct_entry: false,
        direct_exit: false,
        overridden: [false; 9],
    }
}

/// Import `pkt` as a one-piece assembly called `assembly_name` (mirrored or
/// not) and resolve its slots, or say why not.
fn resolved(name: &str, assembly_name: &str, pkt: &[u8], mirror: bool) -> std::result::Result<(Assembly, Vec<SlotUse>), String> {
    let import = import_pkt_bytes(name, name, pkt, &PCodeLibrary::default()).map_err(|e| e.to_string())?;
    let sub = import.subassembly;
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: assembly_name.to_owned(),
        pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror }],
    };
    file.resolve_slots(std::slice::from_ref(&sub), &PCodeLibrary::default()).map_err(|e| e.to_string())
}

/// The outcomes of one case: its table and its summary line.
#[derive(Default)]
struct Tally {
    built: usize,
    skipped: usize,
    refused: usize,
    failures: Vec<String>,
}

impl Tally {
    fn record(&mut self, stem: &str, mode: &str, outcome: &Outcome) {
        match outcome {
            Outcome::Built { sections, points, links, widest, highest } => {
                self.built += 1;
                println!("{stem}\t{mode}\tbuilt\t{sections} sections, {points} points, {links} links, max offset {widest:.2} m, max rise {highest:.2} m");
            }
            Outcome::Skipped(m) => {
                self.skipped += 1;
                println!("{stem}\t{mode}\tn/a\t{m}");
            }
            Outcome::Refused(m) => {
                self.refused += 1;
                if !clear(m) {
                    self.failures.push(format!("{stem}\t{mode}\trefused with an unclear message: {m:?}"));
                }
                println!("{stem}\t{mode}\trefused\t{m}");
            }
            Outcome::Panic(m) => {
                self.failures.push(format!("{stem}\t{mode}\tpanic: {m}"));
                println!("{stem}\t{mode}\tPANIC\t{m}");
            }
            Outcome::Bad(items) => {
                self.failures.push(format!("{stem}\t{mode}\tbad section: {}", items.join("; ")));
                println!("{stem}\t{mode}\tBAD\t{}", items.join("; "));
            }
        }
    }

    fn finish(&self, files: usize, label: &str) {
        println!(
            "\n{label}: {files} files x 2 placements: {} built, {} n/a, {} refused, {} failed",
            self.built,
            self.skipped,
            self.refused,
            self.failures.len()
        );
        assert!(self.failures.is_empty(), "{} of {} placements failed:\n{}", self.failures.len(), files * 2, self.failures.join("\n"));
    }
}

/// Run `f` on every archive file, single and mirrored, tally the outcomes
/// and catch a panic per placement so one bad file does not stop the table.
fn run_case<F>(label: &str, names: &[String], zip: &Zip, f: F)
where
    F: Fn(&str, &[u8], bool) -> Outcome,
{
    let mut tally = Tally::default();
    for name in names {
        let pkt = zip.read(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stem = stem(name);
        for mirror in [false, true] {
            let outcome = match catch_unwind(AssertUnwindSafe(|| f(name, &pkt, mirror))) {
                Ok(o) => o,
                Err(p) => Outcome::Panic(payload_text(p.as_ref())),
            };
            tally.record(&stem, if mirror { "mirror" } else { "single" }, &outcome);
        }
    }
    tally.finish(names.len(), label);
}

/// Two regions on the straight road, one assembly each, meeting at station
/// 50: the join takes the later region's section, and no gap opens.
fn try_join(name_a: &str, pkt_a: &[u8], name_b: &str, pkt_b: &[u8], mirror: bool) -> Outcome {
    let (asm_a, _) = match resolved(name_a, "Region A", pkt_a, mirror) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e),
    };
    let (asm_b, _) = match resolved(name_b, "Region B", pkt_b, mirror) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e),
    };
    let a = road();
    let prof = match profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let d = CorridorData {
        regions: vec![
            Region { start: 0.0, end: 50.0, assembly: "Region A".to_owned(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() },
            Region { start: 50.0, end: 100.0, assembly: "Region B".to_owned(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() },
        ],
        ..corridor_data("Region A")
    };
    let sections = match build(&a, &prof, &[asm_a.clone(), asm_b.clone()], &d, Some(&ground), &Targets::default()) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let mut bad = Vec::new();
    let stations: Vec<f64> = sections.iter().map(|s| s.station).collect();
    if stations.len() != 7 {
        bad.push(format!("7 sections expected (0, 20, 40, 50, 60, 80, 100), got {stations:?}"));
    }
    if stations.windows(2).any(|w| w[0] >= w[1]) {
        bad.push(format!("stations are not increasing: {stations:?}"));
    }
    if sections.iter().any(|s| s.gap_before) {
        bad.push("a gap between two contiguous regions".to_owned());
    }
    let split = sections.iter().position(|s| (s.station - 50.0).abs() <= 1e-9);
    match split {
        None => bad.push("no section at the join station 50".to_owned()),
        Some(i) => match section_at(&a, &prof, &asm_b, 50.0, Some(&ground), &Targets::default()) {
            Ok(Some(alone)) if sections[i].placed == alone.placed => {}
            Ok(Some(_)) => bad.push("the join section is not the later region's assembly".to_owned()),
            Ok(None) => bad.push("the later assembly alone has no section at 50".to_owned()),
            Err(e) => bad.push(format!("the later assembly alone at 50: {e}")),
        },
    }
    match sections.iter().position(|s| (s.station - 40.0).abs() <= 1e-9) {
        None => bad.push("no section at station 40".to_owned()),
        Some(i) => match section_at(&a, &prof, &asm_a, 40.0, Some(&ground), &Targets::default()) {
            Ok(Some(alone)) if sections[i].placed == alone.placed => {}
            Ok(Some(_)) => bad.push("station 40 is not the first region's assembly".to_owned()),
            Ok(None) => bad.push("the first assembly alone has no section at 40".to_owned()),
            Err(e) => bad.push(format!("the first assembly alone at 40: {e}")),
        },
    }
    let split = split.unwrap_or(sections.len());
    let first = check_sections(&sections[..split], &asm_a, mirror, None, None);
    let second = check_sections(&sections[split..], &asm_b, mirror, None, None);
    bad.extend(first.bad.iter().cloned());
    bad.extend(second.bad.iter().cloned());
    if bad.is_empty() {
        Outcome::Built {
            sections: sections.len(),
            points: first.points + second.points,
            links: first.links + second.links,
            widest: first.widest.max(second.widest),
            highest: first.highest.max(second.highest),
        }
    } else {
        bad.dedup();
        Outcome::Bad(bad)
    }
}

/// The curved road with the hand superelevation table. Imported points do
/// not use superelevation (the importer does not carry that flag), so this
/// checks the rest of the section still builds through the setting.
fn try_super(name: &str, pkt: &[u8], mirror: bool) -> Outcome {
    let (assembly, _) = match resolved(name, "Road", pkt, mirror) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e),
    };
    let a = curved_road();
    let prof = match graded_profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let curve = super_curve();
    let settings = SuperelevationSettings::default();
    let targets = Targets { superelevation: Some((std::slice::from_ref(&curve), &settings)), ..Default::default() };
    let sections = match build(&a, &prof, std::slice::from_ref(&assembly), &corridor_data("Road"), Some(&ground), &targets) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let expected = |s: f64| 100.0 + 0.04 * s;
    outcome_from(&assembly, &sections, mirror, Some(&expected), None)
}

/// Elevation slots mapped to the 2 % profile and surface slots to a
/// symmetric 1 % ditch 1 m below grade, on the straight road: every steered
/// point's height is checked. The ditch is symmetric so the mirror check
/// still applies.
fn try_heights(name: &str, pkt: &[u8], mirror: bool) -> Outcome {
    let (assembly, uses) = match resolved(name, "Road", pkt, mirror) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e),
    };
    let mut elev: Vec<SlotUse> = Vec::new();
    let mut surf: Vec<SlotUse> = Vec::new();
    for u in &uses {
        let list = match u.kind {
            TargetKind::Elevation => &mut elev,
            TargetKind::Surface => &mut surf,
            TargetKind::Offset => continue,
        };
        if !list.iter().any(|s| s.point == u.point && s.piece == u.piece && s.slot == u.slot && s.mirrored == u.mirrored) {
            list.push(u.clone());
        }
    }
    if elev.is_empty() && surf.is_empty() {
        return Outcome::Skipped("no elevation or surface target slot".to_owned());
    }
    let a = road();
    let prof = match profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let height = match height_profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let mut ranges: Vec<SlotRange> = Vec::new();
    for u in elev.iter().chain(&surf) {
        if ranges.iter().any(|r| r.piece == u.piece && r.slot == u.slot && r.mirrored == u.mirrored) {
            continue;
        }
        let line = match u.kind {
            TargetKind::Elevation => SlotLine::Profile { alignment: "A".to_owned(), profile: "FG2".to_owned() },
            TargetKind::Surface => SlotLine::Surface { surface: "Surf".to_owned() },
            TargetKind::Offset => unreachable!("only elevation and surface slots are mapped"),
        };
        ranges.push(SlotRange { piece: u.piece, slot: u.slot.clone(), mirrored: u.mirrored, start: 0.0, end: 100.0, line });
    }
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let plane = |_l: &SampleLine| vec![vec![(-1000.0, 89.0), (0.0, 99.0), (1000.0, 89.0)]];
    let mut lines = SlotLines::default();
    lines.alignment("A", &a);
    lines.profile("A", "FG2", &height);
    lines.surface("Surf", &plane);
    let d = CorridorData { slots: SlotMap { ranges }, ..corridor_data("Road") };
    let slotted = vec![SlottedAssembly { assembly, uses, overrides: Vec::new() }];
    let sections = match build_slotted(&a, &prof, &slotted, &d, Some(&ground), &Targets::default(), &lines) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let mut c = check_sections(&sections, &slotted[0].assembly, mirror, None, None);
    let (mut elev_checked, mut surf_checked) = (0usize, 0usize);
    for s in &sections {
        for u in &elev {
            let Some((_, y)) = s.placed.get(&u.point) else { continue };
            elev_checked += 1;
            let Some(z) = height.elevation_at(a.station_to_internal(s.station)) else {
                c.bad.push(format!("station {}: the height profile has no elevation", s.station));
                continue;
            };
            let want = z - s.grade;
            if (y - want).abs() > 1e-6 {
                c.bad.push(format!("station {}: point '{}' at height {y}, not the profile's {want}", s.station, u.point));
            }
        }
        for u in &surf {
            let Some((x, y)) = s.placed.get(&u.point) else { continue };
            surf_checked += 1;
            let want = -1.0 - 0.01 * x.abs();
            if (y - want).abs() > 1e-6 {
                c.bad.push(format!("station {}: point '{}' at ({x}, {y}), not on the surface ({want})", s.station, u.point));
            }
        }
    }
    if !elev.is_empty() && elev_checked == 0 {
        let names: Vec<&str> = elev.iter().map(|u| u.point.as_str()).collect();
        c.bad.push(format!("elevation slots are mapped but none of their points ({}) is placed in any section", names.join(", ")));
    }
    if !surf.is_empty() && surf_checked == 0 {
        let names: Vec<&str> = surf.iter().map(|u| u.point.as_str()).collect();
        c.bad.push(format!("surface slots are mapped but none of their points ({}) is placed in any section", names.join(", ")));
    }
    if c.bad.is_empty() {
        Outcome::Built { sections: c.sections, points: c.points, links: c.links, widest: c.widest, highest: c.highest }
    } else {
        c.bad.dedup();
        Outcome::Bad(c.bad)
    }
}

/// The same files on a 5 km straight road: 251 sections, flat grade.
fn try_long(name: &str, pkt: &[u8], mirror: bool) -> Outcome {
    let (assembly, _) = match resolved(name, "Road", pkt, mirror) {
        Ok(x) => x,
        Err(e) => return Outcome::Refused(e),
    };
    let a = long_road();
    let prof = match long_profile().profile() {
        Ok(p) => p,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let sections = match build(&a, &prof, std::slice::from_ref(&assembly), &corridor_data("Road"), Some(&ground), &Targets::default()) {
        Ok(s) => s,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    if sections.len() != 251 {
        return Outcome::Bad(vec![format!("{} sections over 5 km, not 251", sections.len())]);
    }
    outcome_from(&assembly, &sections, mirror, Some(&|_s: f64| 100.0), None)
}

#[test]
fn regions_with_two_imported_assemblies_meet_at_the_join() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    run_case("join", &names, &zip, |name, pkt, mirror| {
        let i = names.iter().position(|n| n.as_str() == name).expect("the name is in the list");
        let next = &names[(i + 1) % names.len()];
        let pkt_b = zip.read(next).unwrap_or_else(|e| panic!("{next}: {e}"));
        try_join(name, pkt, next, &pkt_b, mirror)
    });
}

#[test]
fn imported_pkts_build_on_a_superelevated_curve() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    run_case("super", &names, &zip, try_super);
}

#[test]
fn a_lane_cross_slope_matches_the_superelevation_table() {
    let a = curved_road();
    let prof = graded_profile().profile().expect("a profile");
    let curve = super_curve();
    let settings = SuperelevationSettings::default();
    let asm = Assembly::basic("Lane", 3.6, -2.0, 0.0, -3.0, 2.0, 4.0);
    let ground = |_l: &SampleLine| vec![vec![(-1000.0, 99.0), (1000.0, 99.0)]];
    let targets = Targets { superelevation: Some((std::slice::from_ref(&curve), &settings)), ..Default::default() };
    // A right-hand curve: the outside lane is the left one.
    let outside = [-2.0, 0.0, 2.0, 6.0, 6.0, 2.0, 0.0, -2.0];
    let inside = [-2.0, -2.0, -2.0, -6.0, -6.0, -2.0, -2.0, -2.0];
    let mut checked = 0;
    for (i, station) in curve.stations().iter().enumerate() {
        let section = section_at(&a, &prof, &asm, *station, Some(&ground), &targets)
            .unwrap_or_else(|e| panic!("station {station}: {e}"))
            .unwrap_or_else(|| panic!("station {station}: no section"));
        for (name, want, side) in [("ETW_L", outside[i], "left"), ("ETW_R", inside[i], "right")] {
            let (x, y) = section.placed.get(name).unwrap_or_else(|| panic!("station {station}: no '{name}'"));
            let got = y / x.abs() * 100.0;
            assert!((got - want).abs() <= 1e-6, "station {station}, {side} lane: {got} %, not the table's {want} %");
            checked += 1;
        }
    }
    assert_eq!(checked, 16, "every hand value is checked");
}

#[test]
fn elevation_and_surface_slots_steer_points_to_their_lines() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    run_case("heights", &names, &zip, try_heights);
}

#[test]
fn every_real_pkt_builds_a_five_kilometre_corridor() {
    let Some((bytes, names)) = archive_files() else { return };
    let zip = Zip::new(&bytes).expect("the archive is a ZIP");
    run_case("long", &names, &zip, try_long);
}
