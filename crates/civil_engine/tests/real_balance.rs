// SPDX-License-Identifier: LGPL-2.1-or-later
//! Not a test: with `CIVIL_REAL_PROJECT=<copy of a project>` set, prints for each alignment
//! with curves how many rows the balance gives (balanced / kept plain) and its warnings, as a
//! markdown table (#2078). Read-only. Run:
//! `CIVIL_REAL_PROJECT=<dir> cargo test -p civil_engine --test real_balance -- --ignored --nocapture`
use civil_engine::alignment::Alignment;
use civil_engine::balance::{alignment_curve_info, plain_fallbacks};
use civil_engine::project::Project;
use civil_engine::superelevation::{calculate_file, SuperFile};

#[test]
#[ignore]
fn real_project_balance_table() {
    let Ok(dir) = std::env::var("CIVIL_REAL_PROJECT") else { return };
    let project = Project::new("real", std::path::Path::new(&dir));
    println!("| alignment | curves | balanced | plain | warnings (plain rows → balanced rows; by kind plain→balanced) |\n|---|---|---|---|---|");
    for data in project.alignments() {
        let name = data.name.clone().unwrap_or_default();
        let a = match Alignment::new(&data) {
            Ok(a) => a,
            Err(e) => {
                println!("| {name} | does not build: {e} | | | |");
                continue;
            }
        };
        if alignment_curve_info(&a).is_empty() {
            continue;
        }
        let file = SuperFile { balance: true, ..Default::default() };
        let (rows, warnings) = calculate_file(&a, &file);
        let plain_file = SuperFile::default();
        let (_plain_rows, plain_warnings) = calculate_file(&a, &plain_file);
        let plain = match plain_fallbacks(&a, &file.settings) {
            Ok(f) => f.fallback.iter().filter(|w| w.is_some()).count(),
            Err(_) => rows.len(),
        };
        let info = alignment_curve_info(&a).len();
        let balanced = info - plain;
        let kinds = ["below the minimum", "too short", "run off", "overlap", "plain row"];
        let count = |ws: &[String], k: &str| ws.iter().filter(|w| w.contains(k)).count();
        let summary: Vec<String> = kinds
            .iter()
            .map(|k| format!("{k} {}→{}", count(&plain_warnings, k), count(&warnings, k)))
            .collect();
        println!("| {name} | {info} | {balanced} | {plain} | {} → {} ({}) |", plain_warnings.len(), warnings.len(), summary.join(", "));
        if std::env::var("CIVIL_REAL_VERBOSE").is_ok() {
            for w in &warnings {
                println!("|  | | | | {w} |");
            }
        }
    }
}
