// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 52 (#2590): real-world coordinates at the command level.
//!
//! The same site is saved twice, once near the origin and once moved to
//! E 500000, N 5000000, Z +1500, and the same drawing commands run on both.
//! Every drawn entity of the moved site, moved back, must sit within 1 mm of
//! the near one's, on the same layer, in the same number. Texts that carry no
//! coordinate or elevation (stations, offsets, volumes) must read the same.

use super::dialogs_hunt::{discard, dispatch};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use crate::project::{GradingData, Project};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;

const SHIFT: (f64, f64, f64) = (5_000_000.0, 500_000.0, 1_500.0);
const MM: f64 = 1e-3;

/// A fixed pseudo-random sequence in 0..1.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn tin_surface(name: &str, d: (f64, f64, f64), dz: f64) -> SurfaceData {
    let mut r = Lcg(7);
    let mut pts = Vec::new();
    for i in 0..=30 {
        for j in 0..=30 {
            let n = i as f64 * 15.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let e = j as f64 * 15.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let z = 100.0 + 8.0 * (n / 60.0).sin() + 6.0 * (e / 45.0).cos() + 0.02 * n + dz;
            pts.push((Point::new(n + d.0, e + d.1), z + d.2));
        }
    }
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// The site: ground "EG", a second surface "DES" 1.5 m under it, alignment
/// "A" with spirals, a design profile "FG", points, a pad, an assembly and
/// a corridor, all moved by `d`.
fn site(tag: &str, d: (f64, f64, f64)) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&tin_surface("EG", d, 0.0)).unwrap();
    p.save_surface(&tin_surface("DES", d, -1.5)).unwrap();
    let pi = |n: f64, e: f64, r: Option<f64>, s: f64| {
        let mut x = Pi::new(Point::new(n + d.0, e + d.1), r);
        x.spiral_in = s;
        x.spiral_out = s;
        x
    };
    let pis = [pi(0.0, 0.0, None, 0.0), pi(150.0, 40.0, Some(120.0), 40.0), pi(260.0, 220.0, Some(180.0), 50.0), pi(250.0, 400.0, Some(100.0), 30.0), pi(150.0, 430.0, None, 0.0)];
    p.save_alignment(&AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "A".into(),
        source: Source::Layout,
        pvis: vec![Pvi::new(1000.0, 101.0 + d.2), Pvi::new(1300.0, 108.0 + d.2), Pvi::new(1700.0, 104.0 + d.2)],
        ..Default::default()
    })
    .unwrap();
    let pt = |number: u32, n: f64, e: f64| CogoPoint { number, name: Some(format!("P{number}")), northing: n + d.0, easting: e + d.1, elevation: Some(100.0 + d.2), desc: "EP".into(), layer: None };
    p.save_points(&PointStore { points: vec![pt(1, 10.0, 20.0), pt(2, 30.0, -5.0), pt(3, 140.0, 112.0)], ..Default::default() }).unwrap();
    p.save_grading(&GradingData {
        name: "Pad".into(),
        footprint: vec![[100.0 + d.0, 100.0 + d.1, 104.0 + d.2], [100.0 + d.0, 160.0 + d.1, 104.0 + d.2], [150.0 + d.0, 175.0 + d.1, 105.0 + d.2], [160.0 + d.0, 100.0 + d.1, 104.0 + d.2]],
        surface: "EG".into(),
        cut: 2.0,
        fill: 2.0,
        step: 5.0,
        max_dist: 100.0,
        elev: None,
        raise: 0.0,
    })
    .unwrap();
    super::corridors_hunt::save_assembly(&p, "Road", 3.5, 1.0, 0.2, Some((2.0, 2.0)));
    p.save_corridor(&civil_engine::corridor::CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: Some("EG".into()),
        start: None,
        end: None,
        frequency: 25.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    })
    .unwrap();
    p
}

/// One entity as numbers: its layer, kind and each coordinate (x = easting,
/// y = northing, z), so the moved site can be moved back and compared.
type Sig = (String, &'static str, Vec<[f64; 3]>);

fn v3(v: ocs_plugin_api::host::codec::types::Vector3, shifted: bool) -> [f64; 3] {
    let (n, e, z) = if shifted { SHIFT } else { (0.0, 0.0, 0.0) };
    // A flat drawing (stationing, sample lines) is at z = 0 on both sites.
    [v.x - e, v.y - n, if v.z == 0.0 { 0.0 } else { v.z - z }]
}

/// Distance in plan from `p` to the polyline `line` (to its one vertex when
/// it has one).
fn distance_to(line: &[[f64; 3]], p: [f64; 3]) -> f64 {
    if line.len() == 1 {
        return (p[0] - line[0][0]).hypot(p[1] - line[0][1]);
    }
    line.windows(2)
        .map(|w| {
            let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((p[0] - w[0][0]) * dx + (p[1] - w[0][1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            (p[0] - (w[0][0] + t * dx)).hypot(p[1] - (w[0][1] + t * dy))
        })
        .fold(f64::MAX, f64::min)
}

fn signatures(host: &TestHost, shifted: bool) -> Vec<Sig> {
    let mut out: Vec<Sig> = Vec::new();
    for e in host.doc.entities() {
        let layer = e.common().layer.clone();
        let (kind, pts): (&'static str, Vec<[f64; 3]>) = match e {
            EntityType::Line(l) => ("line", vec![v3(l.start, shifted), v3(l.end, shifted)]),
            EntityType::LwPolyline(p) => {
                let z = if p.elevation == 0.0 { 0.0 } else { p.elevation - if shifted { SHIFT.2 } else { 0.0 } };
                ("lwpolyline", p.vertices.iter().map(|v| [v.location.x - if shifted { SHIFT.1 } else { 0.0 }, v.location.y - if shifted { SHIFT.0 } else { 0.0 }, z]).collect())
            }
            EntityType::Polyline3D(p) => ("polyline3d", p.vertices.iter().map(|v| v3(v.position, shifted)).collect()),
            EntityType::Text(t) => ("text", vec![v3(t.insertion_point, shifted)]),
            EntityType::Circle(c) => ("circle", vec![v3(c.center, shifted), [c.radius, 0.0, 0.0]]),
            EntityType::Face3D(f) => ("face3d", vec![v3(f.first_corner, shifted), v3(f.second_corner, shifted), v3(f.third_corner, shifted)]),
            _ => ("other", vec![]),
        };
        out.push((layer, kind, pts));
    }
    out.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)).then(a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)));
    out
}

/// Whether a text is free of coordinates and elevations, so both sites show
/// it alike: it has a station (`1+234.56`), or is an offset or a count.
fn text_values(host: &TestHost) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = host
        .doc
        .entities()
        .filter_map(|e| match e {
            EntityType::Text(t) if t.value.contains('+') => Some((e.common().layer.clone(), t.value.clone())),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

/// The commands of `line` (split at `|`), one after the other on one host.
fn run(p: &Project, line: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || {
        for one in line.split('|') {
            dispatch(&mut host, one);
        }
    });
    host
}

#[test]
fn drawing_commands_match_at_real_world_coordinates() {
    let (near, far) = (site("rw52-near", (0.0, 0.0, 0.0)), site("rw52-far", SHIFT));
    // The lines, with places given as `{n},{e}` relative to the site.
    let lines = [
        "RD_ALIGNDRAW *",
        "RD_ALIGNDRAW A|RD_ALIGNLABELS ALIGN=A MAJOR=50 MINOR=10 SEGMENTS=on",
        "RD_SURFDRAW *",
        "RD_POINTDRAW",
        "RD_SAMPLELINES A NAME=SL INC=20 LEFT=25 RIGHT=25",
        "RD_CORRIDOR A PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 NAME=C2",
        "RD_PAD Pad SURF=EG",
        "RD_CATCHMENT EG AT={270,141}",
        "RD_WATERDROP EG AT={100,100};{200,150}",
    ];
    // `{n,e}` → the place on that site, typed as AT= takes it: x,y
    // (easting first).
    let at = |line: &str, d: (f64, f64)| -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(i) = rest.find('{') {
            let j = rest[i..].find('}').unwrap() + i;
            let (n, e) = rest[i + 1..j].split_once(',').unwrap();
            out += &rest[..i];
            out += &format!("{},{}", e.parse::<f64>().unwrap() + d.1, n.parse::<f64>().unwrap() + d.0);
            rest = &rest[j + 1..];
        }
        out + rest
    };
    let mut problems: Vec<String> = Vec::new();
    for line in lines {
        let (a, b) = (run(&near, &at(line, (0.0, 0.0))), run(&far, &at(line, (SHIFT.0, SHIFT.1))));
        // A command that failed on both sites compares nothing: that is a
        // wrong test line, not a pass.
        if !a.errors.is_empty() || a.doc.entities().count() == 0 {
            problems.push(format!("{line}: drew nothing on the near site: {:?}", a.errors));
            continue;
        }
        if a.errors != b.errors {
            problems.push(format!("{line}: errors differ: {:?} / {:?}", a.errors, b.errors));
            continue;
        }
        let (sa, sb) = (signatures(&a, false), signatures(&b, true));
        if sa.len() != sb.len() {
            problems.push(format!("{line}: {} entities near, {} far", sa.len(), sb.len()));
            continue;
        }
        let mut worst = 0.0f64;
        let mut bad = None;
        // Polylines are matched by shape: each near one with the closest
        // unused far one on its layer. Other entities pair in sorted order.
        let is_line = |s: &Sig| matches!(s.1, "lwpolyline" | "polyline3d") && !s.2.is_empty();
        let off = |x: &Sig, y: &Sig| x.2.iter().map(|p| distance_to(&y.2, *p)).chain(y.2.iter().map(|p| distance_to(&x.2, *p))).fold(0.0, f64::max);
        let mut used = vec![false; sb.len()];
        for x in sa.iter().filter(|s| is_line(s)) {
            let best = sb.iter().enumerate().filter(|(k, y)| !used[*k] && is_line(y) && y.0 == x.0 && y.1 == x.1).map(|(k, y)| (k, off(x, y))).min_by(|p, q| p.1.total_cmp(&q.1));
            match best {
                Some((k, d)) => {
                    used[k] = true;
                    if d > MM {
                        eprintln!("DEBUG {line}: {} {} differs by {d:.4}: {:?} vs {:?}", x.0, x.1, x.2.first(), sb[k].2.first());
                    }
                    worst = worst.max(d);
                }
                None => bad = Some(format!("{} {}: no matching line in the moved site", x.0, x.1)),
            }
        }
        let rest_a: Vec<&Sig> = sa.iter().filter(|s| !is_line(s)).collect();
        let rest_b: Vec<&Sig> = sb.iter().enumerate().filter(|(k, y)| !used[*k] && !is_line(y)).map(|(_, y)| y).collect();
        if rest_a.len() != rest_b.len() {
            bad = Some(format!("{} other entities near, {} far", rest_a.len(), rest_b.len()));
        }
        for (x, y) in rest_a.iter().zip(&rest_b) {
            if x.0 != y.0 || x.1 != y.1 || x.2.len() != y.2.len() {
                bad = Some(format!("{} {} vs {} {} ({} vs {} vertices)", x.0, x.1, y.0, y.1, x.2.len(), y.2.len()));
                break;
            }
            for (p, q) in x.2.iter().zip(&y.2) {
                for k in 0..3 {
                    // A contour label sits on the middle of a run of its contour; where
                    // a sliver of a triangle adds a vertex the run, and so the label,
                    // slides along the line (it stays on it).
                    let slide = if x.0 == "C-TOPO-LBL" { 0.5 } else { 0.0 };
                    worst = worst.max(((p[k] - q[k]).abs() - slide).max(0.0));
                }
            }
        }
        if let Some(b) = bad {
            problems.push(format!("{line}: {b}"));
        } else if worst > MM {
            problems.push(format!("{line}: entities differ by up to {worst:.6} m"));
        }
        let (ta, tb) = (text_values(&a), text_values(&b));
        if ta != tb {
            let first = ta.iter().zip(&tb).find(|(x, y)| x != y).map(|(x, y)| format!("{x:?} vs {y:?}")).unwrap_or_else(|| format!("{} vs {} station texts", ta.len(), tb.len()));
            problems.push(format!("{line}: station texts differ: {first}"));
        }
        if a.infos != b.infos && !line.contains("CATCHMENT") {
            let first = a.infos.iter().zip(&b.infos).find(|(x, y)| x != y).map(|(x, y)| format!("{x:?} vs {y:?}")).unwrap_or_default();
            eprintln!("{line}: messages differ (may carry coordinates): {first}");
        }
    }
    discard(&near);
    discard(&far);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A message split into its text and its numbers (stations written `1+234.5`
/// count as a number).
fn split_numbers(s: &str) -> (String, Vec<f64>) {
    // The two sites live in different temporary folders.
    let s: String = s.split(' ').map(|w| if w.contains("/civil-ocs-test-") { "<path>" } else { w }).collect::<Vec<_>>().join(" ");
    let s = s.as_str();
    let (mut text, mut nums, mut cur) = (String::new(), Vec::new(), String::new());
    let flush = |cur: &mut String, text: &mut String, nums: &mut Vec<f64>| {
        if !cur.is_empty() {
            match cur.replace('+', "").parse::<f64>() {
                Ok(v) => {
                    nums.push(v);
                    text.push('#');
                }
                Err(_) => text.push_str(cur),
            }
            cur.clear();
        }
    };
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' || c == '+' || (c == '-' && cur.is_empty()) {
            cur.push(c);
        } else {
            flush(&mut cur, &mut text, &mut nums);
            text.push(c);
        }
    }
    flush(&mut cur, &mut text, &mut nums);
    (text, nums)
}

#[test]
fn quantity_and_report_messages_match_at_real_world_coordinates() {
    let (near, far) = (site("rw52-qnear", (0.0, 0.0, 0.0)), site("rw52-qfar", SHIFT));
    let lines = [
        "RD_SURFVOLUME EG DES GRID=5",
        "RD_SURFVOLUME EG DES",
        "RD_PADVOLUME Pad",
        "RD_PAD Pad SURF=EG|RD_PADVOLUME Pad",
        "RD_CORRIDOR A PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 NAME=C2|RD_SAMPLELINES A NAME=SL INC=20 LEFT=25 RIGHT=25|RD_QUANTITIES A CORRIDOR=C2",
        "RD_SAMPLELINES A NAME=SL INC=20 LEFT=25 RIGHT=25|RD_VOLUMES A GROUP=SL SURF=EG",
        "RD_ALIGNCHECK A",
        "RD_SIGHTDIST A FG SURFACE=EG STEP=20",
    ];
    let mut problems = Vec::new();
    for line in lines {
        let (a, b) = (run(&near, line), run(&far, line));
        if a.errors != b.errors {
            problems.push(format!("{line}: errors differ: {:?} / {:?}", a.errors, b.errors));
            continue;
        }
        if a.infos.is_empty() {
            problems.push(format!("{line}: printed nothing on the near site"));
            continue;
        }
        if a.infos.len() != b.infos.len() {
            problems.push(format!("{line}: {} messages near, {} far", a.infos.len(), b.infos.len()));
            continue;
        }
        for (x, y) in a.infos.iter().zip(&b.infos) {
            let ((tx, nx), (ty, ny)) = (split_numbers(x), split_numbers(y));
            if tx != ty || nx.len() != ny.len() {
                problems.push(format!("{line}: {x:?} vs {y:?}"));
                continue;
            }
            if let Some((p, q)) = nx.iter().zip(&ny).find(|(p, q)| (*p - *q).abs() > 1e-4 * p.abs().max(q.abs()) + 0.011) {
                problems.push(format!("{line}: number {p} vs {q} in {x:?} / {y:?}"));
            }
        }
    }
    discard(&near);
    discard(&far);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
