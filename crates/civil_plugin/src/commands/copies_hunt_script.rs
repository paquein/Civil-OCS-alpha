// SPDX-License-Identifier: GPL-3.0-or-later
//! Scripted bug hunt on copies of real projects (#ignored, like
//! `copies_hunt`). `HUNT_ROOT` names a folder of project copies (it writes
//! into them); `HUNT_SCRIPT` a text file of lines run in order through one
//! fake-host drawing per project, as a user would type them:
//! - `@project <name>` opens a project and starts a new drawing;
//! - `@poly <var> open|closed x,y;x,y;…` adds a lightweight polyline,
//!   `@poly3 <var> open|closed x,y,z;…` a 3D polyline; `$var` in later lines
//!   is its handle (hex);
//! - `@dialog <command>` runs the bare command, answers each dialog step
//!   with its defaults (up to 8) and runs a dispatched line;
//! - `@scan` scans the drawing and the project files for NaN/inf;
//! - anything else is a command line (`$var` replaced).
//!
//! `cargo test --release -p civil_plugin copies_hunt_script -- --ignored --nocapture`

use super::dialogs_hunt::dispatch;
use super::profiles_hunt::{with_config, TestHost};
use crate::project::Project;
use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex, Polyline3D};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::{EntityType, HostApi};
use std::collections::HashMap;
use std::time::Instant;

fn run(p: &Project, host: &mut TestHost, line: &str) {
    host.infos.clear();
    host.errors.clear();
    host.interactive = 0;
    host.started.clear();
    let t = Instant::now();
    let r = with_config(p, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(host, line))));
    let ms = t.elapsed().as_millis();
    let tag = if r.is_err() { "PANIC" } else if ms > 3000 { "SLOW" } else if !host.errors.is_empty() { "ERR" } else { "ok" };
    let msg = |v: &[String]| v.iter().filter(|s| !s.contains("PI grips")).map(|s| s.chars().take(3000).collect::<String>()).collect::<Vec<_>>().join(" || ");
    eprintln!("[{tag}] {ms}ms {} :: {line}\n   info: {}\n   err: {}\n   interactive={} ents={}", p.name, msg(&host.infos), msg(&host.errors), host.interactive, host.doc.entities().count());
}

fn dialog(p: &Project, host: &mut TestHost, cmd: &str) {
    use ocs_plugin_api::dialog::DialogResponse;
    use ocs_plugin_api::host::CommandStep;
    run(p, host, cmd);
    let Some(mut command) = host.started.pop() else {
        eprintln!("[DLG] {cmd}: no interactive started");
        return;
    };
    for k in 0..8 {
        let Some(def) = command.modal_dialog() else {
            eprintln!("[DLG] {cmd}: step {k}: no dialog (prompt {:?})", command.prompt());
            return;
        };
        let titles: Vec<String> = super::dialogs_hunt::defaults(&def).into_iter().map(|(k, v)| format!("{k}={v:?}")).collect();
        eprintln!("[DLG] {cmd}: step {k} '{}': {}", def.title, titles.join(" ").chars().take(1500).collect::<String>());
        let step = with_config(p, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| command.on_dialog_response(DialogResponse::Submitted(super::dialogs_hunt::defaults(&def))))));
        match step {
            Err(_) => {
                eprintln!("[PANIC] {cmd}: dialog step {k}");
                return;
            }
            Ok(CommandStep::Dispatch(l)) => {
                eprintln!("[DLG] {cmd}: dispatches {l}");
                run(p, host, &l);
                return;
            }
            Ok(CommandStep::NeedPoint) => {
                if let Some(again) = command.modal_dialog() {
                    if again.title == def.title && format!("{:?}", again) .len() > 0 && super::dialogs_hunt::defaults(&again).len() == super::dialogs_hunt::defaults(&def).len() && format!("{again:?}").contains("rror") {
                        eprintln!("[DLG] {cmd}: refused/reopened: {}", format!("{again:?}").chars().take(600).collect::<String>());
                    }
                    continue;
                }
                eprintln!("[DLG] {cmd}: asks for a point: {:?}", command.prompt());
                return;
            }
            Ok(other) => {
                eprintln!("[DLG] {cmd}: ends {other:?}");
                return;
            }
        }
    }
}

fn scan(p: &Project, host: &TestHost) {
    let mut bad = 0;
    for e in host.doc.entities() {
        let txt = format!("{e:?}");
        if txt.contains("NaN") || txt.contains("inf,") || txt.contains("inf ") {
            bad += 1;
            if bad < 5 {
                eprintln!("[BADENT] layer {}: {}", e.common().layer, txt.chars().take(300).collect::<String>());
            }
        }
    }
    let mut layers: std::collections::BTreeMap<String, usize> = Default::default();
    for e in host.doc.entities() {
        *layers.entry(e.common().layer.clone()).or_default() += 1;
    }
    eprintln!("   drawing: {bad} bad entities; layers {layers:?}");
    fn files(dir: &std::path::Path) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                files(&path);
                continue;
            }
            let Some(ext) = path.extension().and_then(|x| x.to_str()) else { continue };
            if !["csv", "html", "json", "txt"].contains(&ext) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            for (i, l) in text.lines().enumerate() {
                if l.contains("NaN") || l.contains(",nan") || l.contains(">nan<") || l.contains("inf,") || l.contains("infinity") || l.contains(">inf<") || l.contains("-inf") {
                    eprintln!("[BADNUM] {}:{}: {}", path.display(), i + 1, l.chars().take(300).collect::<String>());
                    break;
                }
            }
        }
    }
    files(&p.dir);
}

#[test]
#[ignore]
fn copies_hunt_script() {
    let (Ok(root), Ok(script)) = (std::env::var("HUNT_ROOT"), std::env::var("HUNT_SCRIPT")) else { return };
    let root = std::path::PathBuf::from(root);
    let text = std::fs::read_to_string(script).unwrap();
    let mut project: Option<Project> = None;
    let mut host = TestHost::new();
    let mut vars: HashMap<String, String> = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut line = line.to_string();
        let mut keys: Vec<&String> = vars.keys().collect();
        keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
        for k in keys {
            line = line.replace(&format!("${k}"), &vars[k]);
        }
        if let Some(name) = line.strip_prefix("@project ") {
            project = Some(Project::open(&root, name.trim()).unwrap());
            host = TestHost::new();
            eprintln!("== project {name}");
            continue;
        }
        let Some(p) = project.as_ref() else { panic!("no @project before {line}") };
        if let Some(cmd) = line.strip_prefix("@dialog ") {
            dialog(p, &mut host, cmd.trim());
            continue;
        }
        if line == "@scan" {
            scan(p, &host);
            continue;
        }
        if let Some(rest) = line.strip_prefix("@poly") {
            let three = rest.starts_with('3');
            let mut it = rest.trim_start_matches('3').split_whitespace();
            let (var, closed, pts) = (it.next().unwrap(), it.next().unwrap() == "closed", it.next().unwrap());
            let pts: Vec<Vec<f64>> = pts.split(';').map(|q| q.split(',').map(|v| v.parse().unwrap()).collect()).collect();
            let h = if three {
                let mut pl = Polyline3D::new();
                for q in &pts {
                    pl.add_vertex(Vector3::new(q[0], q[1], q[2]));
                }
                pl.flags.closed = closed;
                host.add_entity(EntityType::Polyline3D(pl))
            } else {
                let mut lw = LwPolyline::new();
                for q in &pts {
                    lw.add_vertex(LwVertex::with_bulge(Vector2::new(q[0], q[1]), q.get(2).copied().unwrap_or(0.0)));
                }
                lw.is_closed = closed;
                host.add_entity(EntityType::LwPolyline(lw))
            };
            vars.insert(var.to_string(), format!("{:X}", u64::from(h)));
            continue;
        }
        run(p, &mut host, &line);
    }
}
