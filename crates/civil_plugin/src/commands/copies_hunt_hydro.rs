// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt of the reports, the Report Creator and the hydraulics on
//! copies of real projects (#ignored, like `copies_hunt`). `HUNT_ROOT`
//! names a folder of project copies; it writes into them. `HUNT_ONLY=a,b`
//! limits the projects, `HUNT_ALIGNS=n` the alignments per project (3).
//! Afterwards every CSV/HTML/JSON it wrote is scanned for NaN and inf, and
//! the river and pipe results for physically wrong values.
//! `cargo test --release -p civil_plugin hydro_reports_hunt -- --ignored --nocapture`

use super::dialogs_hunt::dispatch;
use super::profiles_hunt::{with_config, TestHost};
use crate::project::Project;
use civil_engine::report_creator::{self as rc, sources::SourceKind, ColumnDef, Template};
use std::time::Instant;

fn tok(s: &str) -> String {
    s.replace(' ', "_")
}

thread_local! {
    /// One drawing per project, so views drawn early are redrawn by later
    /// runs, as in a real session.
    static HOST: std::cell::RefCell<TestHost> = std::cell::RefCell::new(TestHost::new());
}

fn new_drawing() {
    HOST.with(|h| *h.borrow_mut() = TestHost::new());
}

fn run(p: &Project, line: &str) -> (Vec<String>, Vec<String>) {
    HOST.with(|h| {
        let mut host = h.borrow_mut();
        host.infos.clear();
        host.errors.clear();
        host.interactive = 0;
        host.started.clear();
        let t = Instant::now();
        let r = with_config(p, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(&mut host, line))));
        let ms = t.elapsed().as_millis();
        let tag = if r.is_err() { "PANIC" } else if ms > 5000 { "SLOW" } else if !host.errors.is_empty() { "ERR" } else { "ok" };
        let msg = |v: &[String]| v.iter().filter(|s| !s.contains("PI grips")).map(|s| s.chars().take(700).collect::<String>()).collect::<Vec<_>>().join(" || ");
        eprintln!("[{tag}] {ms}ms {} :: {line}\n   info: {}\n   err: {}\n   interactive={} ents={}", p.name, msg(&host.infos), msg(&host.errors), host.interactive, host.doc.entities().count());
        (host.infos.clone(), host.errors.clone())
    })
}

/// Drawn entities with non-finite coordinates or NaN text.
fn scan_drawing(p: &Project) {
    HOST.with(|h| {
        let host = h.borrow();
        let mut bad = 0;
        for e in host.doc.entities() {
            let txt = format!("{e:?}");
            if txt.contains("NaN") || txt.contains("inf,") || txt.contains("inf ") {
                bad += 1;
                if bad < 5 {
                    eprintln!("[BADENT] {} layer {}: {}", p.name, e.common().layer, txt.chars().take(300).collect::<String>());
                }
            }
        }
        let mut layers: std::collections::BTreeMap<String, usize> = Default::default();
        for e in host.doc.entities() {
            *layers.entry(e.common().layer.clone()).or_default() += 1;
        }
        eprintln!("   drawing {}: {bad} bad entities; layers {:?}", p.name, layers);
    });
}

/// Every file under `dir` (recursively) with "NaN"/"inf" in it.
fn scan_bad_numbers(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let path = e.path();
        if path.is_dir() {
            scan_bad_numbers(&path);
            continue;
        }
        let Some(ext) = path.extension().and_then(|x| x.to_str()) else { continue };
        if !["csv", "html", "json"].contains(&ext) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for (i, l) in text.lines().enumerate() {
            let low = l.to_ascii_lowercase();
            if low.contains("nan") && (l.contains("NaN") || l.contains(",nan") || l.contains(">nan<")) || low.contains(",inf") || low.contains("infinity") || l.contains(">inf<") || l.contains("-inf") {
                eprintln!("[BADNUM] {}:{}: {}", path.display(), i + 1, l.chars().take(300).collect::<String>());
                break;
            }
        }
    }
}

fn first_last_eg(p: &Project, an: &str) -> Option<(f64, f64)> {
    let prs = p.profiles(an);
    let eg = prs.iter().find(|q| q.name.contains("EG")).or_else(|| prs.first())?;
    Some((eg.pvis.first()?.elevation, eg.pvis.last()?.elevation))
}

#[test]
#[ignore]
fn hydro_reports_hunt() {
    let Ok(root) = std::env::var("HUNT_ROOT") else { return };
    let root = std::path::PathBuf::from(root);
    let only = std::env::var("HUNT_ONLY").ok();
    let per = std::env::var("HUNT_ALIGNS").ok().and_then(|s| s.parse().ok()).unwrap_or(3usize);
    for name in Project::list(&root) {
        if only.as_deref().is_some_and(|o| !o.split(',').any(|x| x == name)) {
            continue;
        }
        let p = Project::open(&root, &name).unwrap();
        new_drawing();
        let aligns: Vec<String> = p.alignments().iter().filter_map(|a| a.name.clone()).collect();
        let corridors = p.corridors();
        let surfaces: Vec<String> = p.surfaces().iter().map(|s| s.name.clone()).collect();
        let surf = surfaces.iter().find(|s| s.contains("Exist") || s.contains("Las") || s.contains("EG")).or(surfaces.first()).cloned().unwrap_or_default();
        eprintln!("== {name}: {} alignments, {} corridors, surfaces {:?} (using {surf})", aligns.len(), corridors.len(), surfaces);
        // ---- reports
        run(&p, "RD_REPORTS");
        for an in aligns.iter().take(per) {
            let a = tok(an);
            for r in ["RD_RPTSTAEQ", "RD_RPTSPEEDS", "RD_RPTSUPER", "RD_RPTPOINTSTAOFF", "RD_RPTCURVES", "RD_RPTCROSSINGS"] {
                run(&p, &format!("{r} {a}"));
            }
            run(&p, &format!("RD_RPTCURVES {a} TABLE=yes AT=0:0"));
            run(&p, &format!("RD_RPTPOINTSTAOFF {a} FROM=0 TO=100"));
            let prs = p.profiles(an);
            for pr in &prs {
                run(&p, &format!("RD_RPTGRADEBREAKS {} ALIGN={a}", tok(&pr.name)));
            }
            if prs.len() >= 2 {
                run(&p, &format!("RD_RPTPROFDIFF {} WITH={} ALIGN={a} STEP=20", tok(&prs[0].name), tok(&prs[1].name)));
                run(&p, &format!("RD_RPTPROFDIFF {} WITH={} ALIGN={a} STEP=0.5 FROM=10 TO=12", tok(&prs[1].name), tok(&prs[0].name)));
            }
        }
        for c in &corridors {
            let cn = tok(&c.name);
            for r in ["RD_RPTSLOPESTAKE", "RD_RPTPOINTCODES", "RD_RPTREGIONS", "RD_RPTSHAPEAREAS", "RD_RPTCORRSUMMARY"] {
                run(&p, &format!("{r} {cn}"));
            }
            run(&p, &format!("RD_RPTSLOPESTAKE {cn} STEP=50 SURF={}", tok(&surf)));
        }
        for s in &surfaces {
            let s = tok(s);
            run(&p, &format!("RD_RPTELEVBANDS {s}"));
            run(&p, &format!("RD_RPTELEVBANDS {s} BREAKS=500,600"));
            run(&p, &format!("RD_RPTSLOPEBANDS {s} RANGES=7"));
            run(&p, &format!("RD_RPTSURFPOINTS {s} OUT=csv"));
        }
        for r in ["RD_RPTCURBRETURNS", "RD_RPTMASSHAUL", "RD_RPTSECTIONVIEWS", "RD_RPTSURFVOLUMES", "RD_RPTPOINTLIST", "RD_RPTPOINTINVERSE", "RD_RPTDESCKEYS", "RD_RPTINVENTORY", "RD_RPTDATAREFS", "RD_RPTSHEETS"] {
            run(&p, r);
            run(&p, &format!("{r} OUT=html"));
        }
        // ---- hydraulics: river on alignments with sample lines.
        run(&p, "RD_IDF EXAMPLE");
        let mut rivers = 0;
        for an in aligns.iter().take(per) {
            let a = tok(an);
            let groups = p.sample_groups(an);
            let g = match groups.first() {
                Some(g) => g.name.clone(),
                None => {
                    run(&p, &format!("RD_SAMPLELINES {a} NAME=hunt_rv INC=25 LEFT=60 RIGHT=60"));
                    "hunt_rv".into()
                }
            };
            let dir = match first_last_eg(&p, an) {
                Some((s, e)) if e > s => "upstream",
                _ => "downstream",
            };
            let rv = format!("hrv_{rivers}");
            rivers += 1;
            let mut asurf = surf.clone();
            for s in std::iter::once(&surf).chain(surfaces.iter()) {
                let (_, e) = run(&p, &format!("RD_RIVER {rv} ALIGN={a} GROUP={} SURF={} STATIONING={dir} FLOW=low:0.5,mid:5,big:60", tok(&g), tok(s)));
                if e.is_empty() {
                    asurf = s.clone();
                    break;
                }
            }
            run(&p, &format!("RD_RIVER {rv} INFO"));
            for (regime, up, down) in [("sub", "CRITICAL", "NORMAL"), ("sub", "CRITICAL", "CRITICAL"), ("sub", "CRITICAL", "NORMAL:0.002"), ("super", "CRITICAL", "NORMAL"), ("super", "NORMAL:0.01", "NORMAL"), ("mixed", "CRITICAL", "NORMAL"), ("mixed", "NORMAL", "WS:0")] {
                let down = if down == "WS:0" {
                    // A known WS a metre over the lowest ground of the project.
                    match first_last_eg(&p, an) {
                        Some((s, e)) => format!("WS:{:.2}", if dir == "downstream" { e } else { s } + 1.0),
                        None => "NORMAL".into(),
                    }
                } else {
                    down.into()
                };
                run(&p, &format!("RD_RIVER {rv} REGIME={regime} UP={up} DOWN={down}"));
                let t = Instant::now();
                run(&p, &format!("RD_RIVERRUN {rv}"));
                eprintln!("   riverrun {regime} {up}/{down}: {}ms", t.elapsed().as_millis());
            }
            run(&p, &format!("RD_RIVER {rv} REGIME=sub UP=CRITICAL DOWN=NORMAL QCHANGE=mid:200:8 PFDOWN=big,CRITICAL"));
            // A culvert and a weir between sections.
            let core = p.core();
            let len = core.alignment(an).ok().and_then(|d| civil_engine::alignment::Alignment::new(&d).ok()).map(|al| (al.sta_start, al.sta_end()));
            if let Some((s0, s1)) = len {
                let m = 0.5 * (s0 + s1);
                // Beds from the last run: the weir crest 0.3 m over it, the
                // road over the culvert 2 m over it; and first a crest typed
                // below the bed, which must be refused with a reason.
                let bed_at = |sta: f64| {
                    civil_engine::hydraulics::river::load_results(&p.dir, &rv.replace('_', " "))
                        .and_then(|r| r.profiles.iter().flat_map(|q| q.xs.iter()).min_by(|a, b| (a.station - sta).abs().total_cmp(&(b.station - sta).abs())).map(|x| x.min_el))
                        .unwrap_or(0.0)
                };
                let sc = s0 + (s1 - s0) * 0.3;
                let (bed_c, bed_w) = (bed_at(sc), bed_at(m));
                run(&p, &format!("RD_RIVER {rv} CULVERT ADD STA={sc:.1} D=1200 BARRELS=2 CREST={:.2}", bed_c + 2.0));
                run(&p, &format!("RD_RIVER {rv} WEIR ADD STA={m:.1} CREST=0 LEN=10"));
                run(&p, &format!("RD_RIVERRUN {rv}"));
                run(&p, &format!("RD_RIVER {rv} WEIR ADD STA={m:.1} NAME=Weir_1 CREST={:.2} LEN=10", bed_w + 0.3));
                run(&p, &format!("RD_RIVERRUN {rv}"));
                run(&p, &format!("RD_RIVER {rv} REGIME=mixed"));
                run(&p, &format!("RD_RIVERRUN {rv}"));
            }
            for r in ["RD_RPTRIVERPROFILE", "RD_RPTRIVERXS", "RD_RPTRIVERSTRUCT"] {
                run(&p, &format!("{r} {rv}"));
            }
            // ---- pipes along the alignment.
            let pn = format!("hpn_{a}");
            let t = Instant::now();
            run(&p, &format!("RD_PIPENET {pn} ALIGN={a} SURF={} EVERY=60 OFFSET=3", tok(&asurf)));
            eprintln!("   pipenet: {}ms", t.elapsed().as_millis());
            run(&p, &format!("RD_PIPENET {pn} INFO"));
            run(&p, &format!("RD_PIPEFLOW {pn} STRUCT=S1 Q=0.05 STRUCT=S3 Q=0.4"));
            run(&p, &format!("RD_PIPEFLOW {pn} LIST"));
            run(&p, &format!("RD_PIPERUN {pn}"));
            run(&p, &format!("RD_PIPERUN {pn} DESIGN"));
            run(&p, &format!("RD_PIPECATCH {pn} S2 AREA=1.5 C=0.6"));
            run(&p, &format!("RD_PIPECATCH {pn} S4 AREA=3 C=0.3@1,0.8@2 TC=12"));
            run(&p, &format!("RD_PIPEFLOW {pn} RATIONAL RP=10"));
            run(&p, &format!("RD_PIPERUN {pn}"));
            run(&p, &format!("RD_PIPERUN {pn} DESIGN"));
            run(&p, &format!("RD_PIPENET {pn} TW=normal"));
            run(&p, &format!("RD_PIPERUN {pn}"));
            run(&p, &format!("RD_PIPENET {pn} DRAW"));
            for r in ["RD_RPTPIPES", "RD_RPTSTRUCTURES", "RD_RPTPIPEVIOLATIONS", "RD_RPTSTORMSEWER"] {
                run(&p, &format!("{r} {pn}"));
            }
            run(&p, &format!("RD_PROFILEVIEW {a} AT=0:-3000 NAME=hunt_pv"));
            run(&p, &format!("RD_RIVERRUN {rv}"));
            run(&p, &format!("RD_PIPERUN {pn}"));
            run(&p, &format!("RD_SECTIONVIEWS {a} GROUP={} AT=0,-6000", tok(&g)));
            run(&p, &format!("RD_PIPENET {pn} DRAW"));
        }
        run(&p, "RD_RIVER LIST");
        run(&p, "RD_PIPENET LIST");
        // ---- Report Creator: the shipped examples and one template per
        // source with every field.
        let core = p.core();
        let _ = rc::write_examples_once(&p.dir);
        for (n, mut t) in rc::examples() {
            run(&p, &format!("RD_REPORTRUN {}", tok(n)));
            t.params.object = match t.source.object() {
                rc::sources::ObjectKind::Alignment => aligns.first().cloned(),
                rc::sources::ObjectKind::Corridor => corridors.first().map(|c| c.name.clone()),
                rc::sources::ObjectKind::None => None,
            };
            if t.source == SourceKind::SampleVolumes {
                t.params.corridor = corridors.first().map(|c| c.name.clone());
            }
            let tn = format!("hunt_ex {n}");
            if rc::save_template(&p.dir, &tn, &t).is_ok() {
                run(&p, &format!("RD_REPORTRUN {}", tok(&tn)));
            }
        }
        let first_align = aligns.first().cloned();
        let first_corr = corridors.first().map(|c| c.name.clone());
        for kind in SourceKind::ALL {
            let mut params = rc::sources::Params::default();
            params.object = match kind.object() {
                rc::sources::ObjectKind::Alignment => first_align.clone(),
                rc::sources::ObjectKind::Corridor => first_corr.clone(),
                rc::sources::ObjectKind::None => None,
            };
            if kind.uses(rc::sources::Param::Surface) {
                params.surface = Some(surf.clone());
            }
            if kind == SourceKind::SampleVolumes || kind == SourceKind::MassHaul {
                params.corridor = first_corr.clone();
            }
            let t = Instant::now();
            let set = match rc::sources::load(&core, kind, &params) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[SRC-ERR] {} {:?}: {e}", name, kind);
                    continue;
                }
            };
            eprintln!("   source {:?}: {} fields, {} rows, {}ms", kind, set.fields.len(), set.rows.len(), t.elapsed().as_millis());
            let mut tpl = Template::new(&format!("hunt {}", kind.label()), kind);
            tpl.params = params;
            tpl.columns = set.fields.iter().map(|f| ColumnDef::field(&f.name, &f.name)).collect();
            if let Some(c) = tpl.columns.last_mut() {
                c.total = Some(civil_engine::report::Agg::Count);
            }
            tpl.totals = true;
            let tname = format!("hunt_{kind:?}");
            if let Err(e) = rc::save_template(&p.dir, &tname, &tpl) {
                eprintln!("[TPL-ERR] {e}");
                continue;
            }
            run(&p, &format!("RD_REPORTRUN {tname}"));
        }
        run(&p, "RD_REPORTRUN hunt_RiverResults TABLE AT=0,0");
        scan_bad_numbers(&p.dir.join("reports"));
        scan_bad_numbers(&p.dir.join("hydraulics"));
        physics_check(&p);
        scan_drawing(&p);
    }
}

/// River and pipe results that cannot be right.
fn physics_check(p: &Project) {
    let core = p.core();
    for (r, _stale) in rc::sources::river_runs(&core) {
        for pf in &r.profiles {
            if let Some(e) = &pf.error {
                eprintln!("[PF-ERR] river {} {}: {e}", r.river, pf.name);
            }
            // Upstream first; a structure or a jump sits between two
            // sections, so energy may only fall going down the list.
            let structure_between = |a: f64, b: f64| pf.structures.iter().any(|s| (s.from_station - a).abs() < 1e-6 && (s.to_station - b).abs() < 1e-6 || (s.from_station - b).abs() < 1e-6 && (s.to_station - a).abs() < 1e-6);
            let mut prev: Option<(f64, f64)> = None;
            for x in &pf.xs {
                let bad = |what: &str| eprintln!("[PHYS] river {} {} sta {:.2}: {what} (ws {:.3} min {:.3} eg {:.3} crit {:.3} q {:.3} fr {:.3} warn {:?})", r.river, pf.name, x.station, x.ws, x.min_el, x.egl, x.crit_ws, x.q, x.froude, x.warnings);
                for (k, v) in [("ws", x.ws), ("egl", x.egl), ("v", x.velocity), ("area", x.area), ("tw", x.top_width), ("fr", x.froude), ("alpha", x.alpha), ("slope", x.eg_slope)] {
                    if !v.is_finite() {
                        bad(&format!("non-finite {k}"));
                    }
                }
                if x.ws < x.min_el - 1e-6 {
                    bad("WS below the bed");
                }
                if x.egl < x.ws - 1e-6 {
                    bad("EG below WS");
                }
                if x.area < 0.0 || x.top_width < 0.0 || x.velocity < 0.0 {
                    bad("negative area/width/velocity");
                }
                if let Some((sta, eg)) = prev {
                    if x.egl > eg + 1e-3 && !structure_between(sta, x.station) {
                        bad(&format!("EG rises downstream by {:.3} from sta {:.2}", x.egl - eg, sta));
                    }
                }
                prev = Some((x.station, x.egl));
            }
            for s in &pf.structures {
                if !(s.hw.is_finite() && s.ws_up.is_finite() && s.tw.is_finite()) || s.hw < s.tw - 1e-6 {
                    eprintln!("[PHYS] river {} {} structure {}: hw {:.3} ws_up {:.3} tw {:.3}", r.river, pf.name, s.name, s.hw, s.ws_up, s.tw);
                }
            }
        }
    }
    for (n, _) in rc::sources::pipe_runs(&core) {
        for q in &n.pipes {
            let bad = |what: &str| eprintln!("[PHYS] pipes {} {}: {what} (hgl {:.3}/{:.3} egl {:.3}/{:.3} inv {:.3}/{:.3} rise {:.3} q {:.3} sur {})", n.network, q.id, q.hgl_up, q.hgl_dn, q.egl_up, q.egl_dn, q.inv_up, q.inv_dn, q.rise, q.q, q.surcharged);
            for (k, v) in [("hgl_up", q.hgl_up), ("hgl_dn", q.hgl_dn), ("egl_up", q.egl_up), ("egl_dn", q.egl_dn), ("v", q.velocity), ("slope", q.slope), ("qfull", q.q_full), ("dc", q.critical_depth)] {
                if !v.is_finite() {
                    bad(&format!("non-finite {k}"));
                }
            }
            if q.hgl_up < q.inv_up - 1e-6 || q.hgl_dn < q.inv_dn - 1e-6 {
                bad("HGL below invert");
            }
            if q.surcharged && (q.hgl_up < q.inv_up + q.rise - 1e-6 && q.hgl_dn < q.inv_dn + q.rise - 1e-6) {
                bad("surcharged but HGL below the crown at both ends");
            }
            if q.egl_up < q.hgl_up - 1e-6 || q.egl_dn < q.hgl_dn - 1e-6 {
                bad("EGL below HGL");
            }
            if q.egl_dn > q.egl_up + 1e-3 {
                bad("EGL rises downstream along a pipe");
            }
            if q.depth_up < 0.0 || q.depth_dn < 0.0 {
                bad("negative depth");
            }
        }
    }
}
