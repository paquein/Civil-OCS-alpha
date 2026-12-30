// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt on copies of real projects (#ignored). `HUNT_ROOT` names a
//! folder of project copies; every new command runs on each, timed, with
//! panics caught. Output goes to stderr for a person to read. It writes
//! into the projects (it runs the commands): point it at copies only.
//! `HUNT_ONLY=a,b` limits the projects, `HUNT_EXTRA="line|line"` runs only
//! those lines, `HUNT_DELETE=1` ends with the batch deletes. More, each
//! `=1`: `HUNT_CORR` (crossing pairs get corridors, edges from them),
//! `HUNT_EDITS` (alignment, profile and corridor assembly changes after the
//! intersections), `HUNT_COND` (condition readings in a corridor build),
//! `HUNT_SYNC` (data reference sync and rebuild-after-save, FP_CEPA on
//! LAS-Testing), `HUNT_RENAME` (projected points edited, an alignment
//! renamed and back), `HUNT_GEOM` (T-pair distances).
//! Release timings: `cargo test --release -p civil_plugin copies_hunt --
//! --ignored --nocapture`.

use super::profiles_hunt::{with_config, TestHost};
use super::dialogs_hunt::dispatch;
use crate::project::Project;
use std::time::Instant;

fn tok(s: &str) -> String {
    s.replace(' ', "_")
}

fn run(p: &Project, line: &str) {
    let mut host = TestHost::new();
    let t = Instant::now();
    let r = with_config(p, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(&mut host, line))));
    let ms = t.elapsed().as_millis();
    let tag = if r.is_err() { "PANIC" } else if ms > 5000 { "SLOW" } else { "ok" };
    let msg = |v: &[String]| v.iter().map(|s| s.chars().take(2000).collect::<String>()).collect::<Vec<_>>().join(" || ");
    eprintln!(
        "[{tag}] {}ms {} :: {line}\n   info: {}\n   err: {}\n   ents={} interactive={}",
        ms,
        p.name,
        msg(&host.infos),
        msg(&host.errors),
        host.doc.entities().count(),
        host.interactive
    );
}

#[test]
#[ignore]
fn copies_hunt() {
    let Ok(root) = std::env::var("HUNT_ROOT") else { return };
    let root = std::path::PathBuf::from(root);
    let only = std::env::var("HUNT_ONLY").ok();
    for name in Project::list(&root) {
        if only.as_deref().is_some_and(|o| !o.split(',').any(|x| x == name)) {
            continue;
        }
        let p = Project::open(&root, &name).unwrap();
        if let Ok(extra) = std::env::var("HUNT_EXTRA") {
            extra.split('|').for_each(|l| run(&p, l.trim()));
            continue;
        }
        let t = Instant::now();
        let aligns = p.alignments();
        let corridors = p.corridors();
        let views = p.profile_views();
        let surfaces = p.surfaces();
        eprintln!("== {name}: load {}ms, {} alignments, {} corridors, {} surfaces", t.elapsed().as_millis(), aligns.len(), corridors.len(), surfaces.len());
        let t = Instant::now();
        let rows = crate::inventory::rows(&p, &aligns, &corridors, &views);
        eprintln!("   inventory {}ms: {}", t.elapsed().as_millis(), rows.iter().map(|(k, v)| format!("{k}={}", v.len())).collect::<Vec<_>>().join(" "));
        // Composer round trip.
        for (dir, kind) in [("subassemblies", 0), ("assemblies", 1)] {
            let Ok(rd) = std::fs::read_dir(p.dir.join("composer").join(dir)) else { continue };
            for e in rd.flatten() {
                let path = e.path();
                let before = std::fs::read(&path).unwrap();
                let out = std::env::temp_dir().join("hunt-rt.json");
                let res = if kind == 0 {
                    civil_engine::subassembly::Subassembly::load(&path).and_then(|s| s.save(&out))
                } else {
                    civil_engine::subassembly::AssemblyFile::load(&path).and_then(|s| s.save(&out))
                };
                match res {
                    Err(e) => eprintln!("[RT-ERR] {}: {e:?}", path.display()),
                    Ok(()) => {
                        let after = std::fs::read(&out).unwrap();
                        if after != before {
                            eprintln!("[RT-DIFF] {} ({} -> {} bytes)", path.display(), before.len(), after.len());
                        }
                    }
                }
            }
        }
        if let Ok(c) = std::fs::read(p.dir.join("composer/codes.json")) {
            let out = std::env::temp_dir().join("hunt-codes.json");
            match civil_engine::subassembly::PCodeLibrary::load(&p.dir.join("composer/codes.json")).and_then(|l| l.save(&out)) {
                Err(e) => eprintln!("[RT-ERR] codes: {e:?}"),
                Ok(()) if std::fs::read(&out).unwrap() != c => {
                    eprintln!("[RT-DIFF] codes.json");
                }
                _ => {}
            }
        }
        // HUNT_COND: condition readings in a real corridor build. Each
        // project subassembly's targeted point gets `<target>.FOUND =
        // true`, its width-slope points superelevate, a shoulder point
        // gets `SE.LANE > 0`; superelevation on each corridor alignment;
        // the corridors are built before and after.
        if std::env::var("HUNT_COND").is_ok() {
            for c in &corridors {
                run(&p, &format!("RD_CORRIDOR {} NAME={}", tok(&c.alignment), tok(&c.name)));
                run(&p, &format!("RD_SUPERELEV {} SPEED=60 EMAX=6", tok(&c.alignment)));
            }
            if let Ok(rd) = std::fs::read_dir(p.dir.join("composer/subassemblies")) {
                for e in rd.flatten() {
                    let path = e.path();
                    let Ok(mut s) = civil_engine::subassembly::Subassembly::load(&path) else { continue };
                    let mut said = Vec::new();
                    if let Some((pt, t)) = s.points.iter().find_map(|q| q.target.clone().map(|t| (q.name.clone(), t))) {
                        said.push(format!("{pt}: {:?}", s.set_condition(&pt, Some(&format!("{t}.FOUND = true")))));
                    }
                    for q in &mut s.points {
                        if matches!(q.rule, civil_engine::subassembly::RuleTemplate::WidthSlope { .. }) && !q.shoulder {
                            q.superelevation = true;
                        }
                    }
                    if let Some(pt) = s.points.iter().find(|q| q.shoulder).map(|q| q.name.clone()) {
                        said.push(format!("{pt}: {:?}", s.set_condition(&pt, Some("SE.LANE > 0"))));
                    }
                    eprintln!("   cond {}: {} -> {:?}", s.name, said.join("; "), s.save(&path));
                }
            }
            for c in &corridors {
                run(&p, &format!("RD_CORRIDOR {} NAME={}", tok(&c.alignment), tok(&c.name)));
            }
        }
        run(&p, "RD_CORRIDOR *");
        for c in &corridors {
            run(&p, &format!("RD_CORRIDOR {} NAME={}", tok(&c.alignment), tok(&c.name)));
        }
        let design = |a: &str| -> String {
            corridors.iter().find(|c| c.alignment == a).map(|c| c.profile.clone()).or_else(|| {
                p.profiles(a).into_iter().find(|x| matches!(x.source, civil_engine::profile::Source::Layout)).map(|x| x.name)
            }).map(|n| tok(&n)).unwrap_or_default()
        };
        for a in &aligns {
            let an = tok(a.name.as_deref().unwrap_or(""));
            let raw = a.name.as_deref().unwrap_or("");
            if p.sample_groups(raw).is_empty() && corridors.iter().any(|c| c.alignment == raw) {
                run(&p, &format!("RD_SAMPLELINES {an} NAME=hunt_sl INC=20 LEFT=30 RIGHT=30"));
            }
            let surf = surfaces.first().map(|s| format!(" SURF={}", tok(&s.name))).unwrap_or_default();
            for g in p.sample_groups(a.name.as_deref().unwrap_or("")) {
                let gn = tok(&g.name);
                for c in corridors.iter().filter(|c| Some(&c.alignment) == a.name.as_ref()) {
                    run(&p, &format!("RD_VOLUMES {an} GROUP={gn} CORRIDOR={}{surf}", tok(&c.name)));
                    run(&p, &format!("RD_MASSHAUL {an} GROUP={gn} CORRIDOR={} AT=0,0 NAME=hunt_mh{surf}", tok(&c.name)));
                    run(&p, &format!("RD_MASSHAUL {an} GROUP={gn} CORRIDOR={} AT=0,0 NAME=hunt_mh FREEHAUL=150 SWELL=1.2 SHRINK=0.9{surf}", tok(&c.name)));
                }
                run(&p, &format!("RD_SECTIONVIEWS {an} GROUP={gn} AT=0,-500"));
                if let Some(o) = aligns.iter().find(|o| o.name != a.name) {
                    run(&p, &format!("RD_SECTIONPROJECT VIEW={an}/{gn} ALIGN={}", tok(o.name.as_deref().unwrap_or(""))));
                    run(&p, &format!("RD_SECTIONPROJECT VIEW={an}/{gn} ALIGN={} SWATH=40", tok(o.name.as_deref().unwrap_or(""))));
                }
            }
            run(&p, &format!("RD_VIEWFRAMES {an} NAME=hunt_vf_{an}"));
            run(&p, &format!("RD_SHEETS hunt_vf_{an}"));
            run(&p, &format!("RD_VIEWFRAMES {an} TEMPLATE=plan-only SCALE=1:1000 NAME=hunt_vf2_{an}"));
            run(&p, &format!("RD_SHEETS hunt_vf2_{an} REBUILD"));
        }
        // Intersections between alignments whose plan lines cross.
        let lines: Vec<Vec<[f64; 2]>> = aligns
            .iter()
            .map(|a| {
                civil_engine::alignment::Alignment::new(a)
                    .map(|al| {
                        let n = 200;
                        let s0 = al.internal_start();
                        let s1 = s0 + al.length;
                        (0..=n).filter_map(|i| al.point_at_internal(s0 + (s1 - s0) * i as f64 / n as f64).ok()).map(|q| [q.e, q.n]).collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        let mut done = 0;
        for i in 0..aligns.len() {
            for j in 0..aligns.len() {
                if i == j || done >= 6 || !crosses(&lines[i], &lines[j]) {
                    continue;
                }
                let (ra, rb) = (aligns[i].name.as_deref().unwrap_or(""), aligns[j].name.as_deref().unwrap_or(""));
                let (a, b) = (tok(ra), tok(rb));
                // HUNT_CORR: each crossing pair once, both roads given a
                // corridor first (the first corridor's assembly), edges
                // from the corridors.
                if std::env::var("HUNT_CORR").is_ok() {
                    if j < i {
                        continue;
                    }
                    done += 1;
                    let asm = corridors.first().map(|c| tok(&c.assembly)).unwrap_or_default();
                    for (r, t) in [(ra, &a), (rb, &b)] {
                        if !p.corridors().iter().any(|c| c.alignment == r) {
                            run(&p, &format!("RD_CORRIDOR {t} NAME=hunt_c_{t} PROFILE={} ASSEMBLY={asm}", design(r)));
                        }
                    }
                    run(&p, &format!("RD_INTERSECTION PRIMARY={a} SECONDARY={b} R=10 PPROFILE={} SPROFILE={} NAME=hunt_x{done}", design(ra), design(rb)));
                    continue;
                }
                done += 1;
                run(&p, &format!("RD_INTERSECTION PRIMARY={a} SECONDARY={b} R=10 OFFSET=4 PPROFILE={} SPROFILE={} NAME=hunt_x{done}", design(ra), design(rb)));
            }
        }
        eprintln!("   crossing pairs tried: {done}");
        // T pairs: one alignment's start or end near another's line (not
        // near that one's ends), both with a design profile.
        let mut tees = 0;
        for i in 0..aligns.len() {
            for j in 0..aligns.len() {
                if i == j || tees >= 8 || lines[i].len() < 2 || lines[j].len() < 2 || crosses(&lines[i], &lines[j]) {
                    continue;
                }
                let ends = [lines[j][0], *lines[j].last().unwrap()];
                if std::env::var("HUNT_GEOM").is_ok() {
                    for e in &ends {
                        eprintln!("   geom {} end -> {}: {:.2} m (from its ends {:.1} / {:.1})", aligns[j].name.as_deref().unwrap_or(""), aligns[i].name.as_deref().unwrap_or(""), dist_to(&lines[i], *e), dist(*e, lines[i][0]), dist(*e, *lines[i].last().unwrap()));
                    }
                }
                let near = ends.iter().any(|e| {
                    let far_from_ends = dist(*e, lines[i][0]) > 10.0 && dist(*e, *lines[i].last().unwrap()) > 10.0;
                    dist_to(&lines[i], *e) < 15.0 && far_from_ends
                });
                if !near {
                    continue;
                }
                tees += 1;
                let (ra, rb) = (aligns[i].name.as_deref().unwrap_or(""), aligns[j].name.as_deref().unwrap_or(""));
                let (a, b) = (tok(ra), tok(rb));
                eprintln!("   T pair: {ra} <- {rb} (end {:.2} m off)", ends.iter().map(|e| dist_to(&lines[i], *e)).fold(f64::MAX, f64::min));
                run(&p, &format!("RD_INTERSECTION PRIMARY={a} SECONDARY={b} R=10 PPROFILE={} SPROFILE={} NAME=hunt_t{tees}", design(ra), design(rb)));
                run(&p, &format!("RD_INTERSECTION PRIMARY={a} SECONDARY={b} R=10 OFFSET=4 PPROFILE={} SPROFILE={} NAME=hunt_to{tees}", design(ra), design(rb)));
                // Edges wide enough for the T tolerance to reach the end.
                run(&p, &format!("RD_INTERSECTION PRIMARY={a} SECONDARY={b} R=10 OFFSET=13 PPROFILE={} SPROFILE={} NAME=hunt_tw{tees}", design(ra), design(rb)));
                // Swapped: the primary is the one that ends.
                run(&p, &format!("RD_INTERSECTION PRIMARY={b} SECONDARY={a} R=10 OFFSET=4 PPROFILE={} SPROFILE={} NAME=hunt_tswap{tees}", design(rb), design(ra)));
            }
        }
        eprintln!("   T pairs tried: {tees}");
        for a in &aligns {
            let raw = a.name.as_deref().unwrap_or("");
            let an = tok(raw);
            run(&p, &format!("RD_CULDESAC ALIGN={an} R=15 NAME=hunt_cds_{an}"));
            run(&p, &format!("RD_CULDESAC ALIGN={an} R=30 OFFSET=4 PROFILE={} NAME=hunt_cds2_{an}", design(raw)));
        }
        // Edits after: each road's alignment, profile and corridor
        // assembly change, then what the intersections and sheets say.
        if std::env::var("HUNT_EDITS").is_ok() {
            let p2 = Project::open(&root, &name).unwrap();
            for x in p2.core().intersections().into_iter().filter(|x| x.name.starts_with("hunt ")).take(3) {
                let (pa, sa) = (tok(&x.primary), tok(&x.secondary));
                let st = p2.core().alignment(&x.primary).ok().and_then(|d| d.sta_start).unwrap_or(0.0);
                run(&p2, &format!("RD_ALIGNSTATION {pa} S={}", st + 100.0));
                run(&p2, "RD_INTERSECTION LIST");
                run(&p2, &format!("RD_VIEWFRAMES NAME=hunt_vf_{pa}"));
                run(&p2, &format!("RD_SHEETS hunt_vf_{pa}"));
                run(&p2, &format!("RD_ALIGNSTATION {pa} S={st}"));
                run(&p2, &format!("RD_PROFRAISE {} DZ=0.25 ALIGN={sa}", tok(&x.secondary_profile)));
                run(&p2, &format!("RD_PROFRAISE {} DZ=0.25 ALIGN={pa}", tok(&x.primary_profile)));
                run(&p2, "RD_INTERSECTION LIST");
                // Assembly change on the primary's corridor.
                if let Some(c) = p2.corridors().into_iter().find(|c| c.alignment == x.primary) {
                    let other = p2.corridors().into_iter().map(|o| o.assembly.clone()).find(|a| *a != c.assembly && !a.contains(" - "));
                    if let Some(o) = other {
                        run(&p2, &format!("RD_CORRIDOR {pa} NAME={} ASSEMBLY={}", tok(&c.name), tok(&o)));
                        run(&p2, "RD_INTERSECTION LIST");
                        run(&p2, "RD_REBUILD LIST");
                        run(&p2, "RD_REBUILD CORRIDORS");
                        run(&p2, "RD_INTERSECTION LIST");
                    }
                }
            }
            run(&p2, "RD_CULDESAC LIST");
            run(&p2, "RD_REBUILD *");
        }
        run(&p, "RD_INTERSECTION LIST");
        run(&p, "RD_INTERSECTION REBUILD *");
        run(&p, "RD_CULDESAC LIST");
        // Data references from every other copy.
        for other in Project::list(&root).into_iter().filter(|o| *o != name) {
            let op = Project::open(&root, &other).unwrap();
            if let Some(a) = op.alignments().first() {
                let an = a.name.clone().unwrap_or_default();
                run(&p, &format!("RD_DATAREF ADD KIND=alignment FROM={other} NAME={} AS=ref_{}", tok(&an), tok(&an)));
                run(&p, &format!("RD_DATAREF ADD KIND=alignment FROM=\"{}\" NAME={} AS=refq_{}", root.join(&other).display(), tok(&an), tok(&an)));
                if let Some(pr) = op.profiles(&an).first() {
                    run(&p, &format!("RD_DATAREF ADD KIND=profile FROM={other} NAME={} ALIGN={}", tok(&pr.name), tok(&an)));
                }
            }
            if let Some(s) = op.surfaces().first() {
                run(&p, &format!("RD_DATAREF ADD KIND=surface FROM={other} NAME={} AS=refs_{}", tok(&s.name), tok(&s.name)));
            }
        }
        run(&p, "RD_DATAREF LIST");
        // HUNT_RENAME: points projected onto section views, then edited,
        // renumbered and deleted; an alignment with a mass haul view and
        // section views renamed (and back).
        if std::env::var("HUNT_RENAME").is_ok() {
            let p3 = Project::open(&root, &name).unwrap();
            for a in p3.alignments() {
                let raw = a.name.clone().unwrap_or_default();
                let Some(g) = p3.sample_groups(&raw).into_iter().next() else { continue };
                let an = tok(&raw);
                run(&p3, &format!("RD_SECTIONPROJECT VIEW={an}/{} POINTS=1-100000 SWATH=200", tok(&g.name)));
                run(&p3, "RD_POINTEDIT 3 Z=30");
                run(&p3, "RD_POINTRENUMBER 3 ADD=50000");
                run(&p3, "RD_POINTDEL 50003");
                let hauls = std::fs::read_to_string(p3.dir.join("masshauls.json")).unwrap_or_default();
                run(&p3, &format!("RD_ALIGNRENAME {an} = {raw} renamed"));
                let after = std::fs::read_to_string(p3.dir.join("masshauls.json")).unwrap_or_default();
                let views = std::fs::read_to_string(p3.dir.join("sectionviews.json")).unwrap_or_default();
                eprintln!(
                    "   rename {raw}: masshauls had it {} -> now old {} new {}; sectionviews new {}",
                    hauls.contains(&format!("\"{raw}\"")),
                    after.contains(&format!("\"{raw}\"")),
                    after.contains(&format!("\"{raw} renamed\"")),
                    views.contains(&format!("\"{raw} renamed\""))
                );
                run(&p3, &format!("RD_ALIGNRENAME {}_renamed = {raw}", an));
                break;
            }
        }
        // HUNT_SYNC (FP_CEPA): a corridor on LAS-Testing's referenced
        // alignment and design profile; the source profile raised; SYNC
        // with "rebuild after save" off, then on.
        if std::env::var("HUNT_SYNC").is_ok() && name == "FP_CEPA" {
            if let Ok(src) = Project::open(&root, "LAS-Testing") {
                run(&p, "RD_DATAREF ADD KIND=profile FROM=LAS-Testing NAME=las1_-_FG_1 ALIGN=las1");
                run(&p, "RD_CORRIDOR ref_las1 NAME=hunt_ref_c PROFILE=las1_-_FG_1 ASSEMBLY=Ampliacion1");
                run(&p, "RD_REBUILD hunt_ref_c AUTOREBUILD=off");
                run(&src, "RD_PROFRAISE las1_-_FG_1 DZ=0.5 ALIGN=las1");
                run(&p, "RD_DATAREF LIST");
                run(&p, "RD_DATAREF SYNC ALL");
                run(&p, "RD_REBUILD LIST");
                run(&p, "RD_REBUILD hunt_ref_c AUTOREBUILD=on");
                run(&src, "RD_PROFRAISE las1_-_FG_1 DZ=-0.5 ALIGN=las1");
                run(&p, "RD_DATAREF SYNC NAME=las1_-_FG_1");
                run(&p, "RD_REBUILD LIST");
                // The source alignment restationed: the reference follows.
                run(&src, "RD_ALIGNSTATION las1 S=10");
                run(&p, "RD_DATAREF SYNC ALL");
                run(&src, "RD_ALIGNSTATION las1 S=0");
                run(&p, "RD_DATAREF SYNC ALL");
            }
        }
        run(&p, "RD_DATAREF SYNC ALL");
        run(&p, "RD_PANELCIVIL");
        let p = Project::open(&root, &name).unwrap();
        let t = Instant::now();
        let rows = crate::inventory::rows(&p, &p.alignments(), &p.corridors(), &p.profile_views());
        eprintln!("   inventory after {}ms: {}", t.elapsed().as_millis(), rows.iter().map(|(k, v)| format!("{k}={}", v.len())).collect::<Vec<_>>().join(" "));
        // Batch deletes last.
        if std::env::var("HUNT_DELETE").is_ok() {
            run(&p, "RD_MASSHAUL NAME=hunt_mh DELETE");
            run(&p, "RD_INTERSECTION DELETE hunt_x1");
            run(&p, "RD_CORRDELETE MATCH=hunt*");
            run(&p, "RD_CORRDELETE MATCH=*");
            run(&p, "RD_PROFILEDELETE MATCH=*");
            run(&p, "RD_ALIGNDELETE MATCH=L2*");
            run(&p, "RD_ALIGNDELETE MATCH=*");
            run(&p, "RD_SURFDELETE MATCH=*");
            let p = Project::open(&root, &name).unwrap();
            eprintln!("   after deletes: {} alignments, {} corridors, {} surfaces", p.alignments().len(), p.corridors().len(), p.surfaces().len());
        }
    }
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn dist_to(line: &[[f64; 2]], p: [f64; 2]) -> f64 {
    line.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            dist(p, [a[0] + t * dx, a[1] + t * dy])
        })
        .fold(f64::MAX, f64::min)
}

fn crosses(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    let seg = |p: [f64; 2], q: [f64; 2], r: [f64; 2], s: [f64; 2]| {
        let d = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        d(p, q, r) * d(p, q, s) < 0.0 && d(r, s, p) * d(r, s, q) < 0.0
    };
    a.windows(2).any(|x| b.windows(2).any(|y| seg(x[0], x[1], y[0], y[1])))
}
