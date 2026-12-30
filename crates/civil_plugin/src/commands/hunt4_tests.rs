// SPDX-License-Identifier: GPL-3.0-or-later
//! What workflow hunt 3 (2026-12-02) saw and left: one regression test
//! per item.

#[allow(unused_imports)]
use super::dialogs_hunt::{discard, dispatch, project};
#[allow(unused_imports)]
use super::profiles_hunt::{with_config, TestHost};
#[allow(unused_imports)]
use crate::project::Project;

/// The plugin's own sources outside its tests: (file name, text up to its
/// test module).
fn sources() -> Vec<(String, String)> {
    fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let f = e.unwrap().path();
            if f.is_dir() {
                rs_files(&f, out);
            } else if f.extension().is_some_and(|x| x == "rs") {
                out.push(f);
            }
        }
    }
    let mut files = vec![];
    rs_files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    files
        .into_iter()
        .filter_map(|f| {
            let file = f.file_name().unwrap().to_string_lossy().to_string();
            if file.ends_with("_hunt.rs") || file.ends_with("_tests.rs") || file.starts_with("perf_") {
                return None;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            let body = text.find("#[cfg(test)]\nmod ").map_or(text.as_str(), |cut| &text[..cut]).to_owned();
            Some((file, body))
        })
        .collect()
}

/// The code lines of the sources that are not comments: (file:line, text).
fn code_lines() -> Vec<(String, String)> {
    let mut out = vec![];
    for (file, body) in sources() {
        for (n, line) in body.lines().enumerate() {
            let t = line.trim_start();
            if !t.starts_with("//") && !t.starts_with("assert") && !t.contains("println!(") {
                out.push((format!("{file}:{}", n + 1), line.to_owned()));
            }
        }
    }
    out
}

/// Hunt 3: 33 result lines wrote the plural out after a count (`{n}
/// entities`), so one entity read `1 entities`: `plural` only added an
/// `s` and could not say `entity`. It gives the word's own plural now, and
/// no line counts entities, vertices or boundaries by hand.
#[test]
fn a_count_of_one_is_never_followed_by_a_plural_written_out() {
    use super::common::plural;
    assert_eq!([plural(1, "entity"), plural(2, "plan entity"), plural(1, "vertex"), plural(4, "vertex"), plural(2, "boundary"), plural(2, "fix")], ["1 entity", "2 plan entities", "1 vertex", "4 vertices", "2 boundaries", "2 fixes"]);
    let mut bad = vec![];
    for (at, line) in code_lines() {
        for word in ["entities", "vertices", "boundaries"] {
            for (i, _) in line.match_indices(word) {
                // `{n} entities`, `{} plan and 3D entities`: a count, then
                // up to three plain words, then the plural.
                let before = line[..i].trim_end();
                let lead: Vec<&str> = before.rsplitn(5, ' ').collect();
                let counted = lead.iter().take(4).position(|w| w.ends_with('}')).is_some_and(|k| lead[..k].iter().all(|w| !["the", "of", "shows"].contains(w) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')));
                let needs_two = before.ends_with("at least {min}") || before.ends_with("{outers} outer");
                if counted && line[..i].contains('"') && !needs_two {
                    bad.push(format!("{at}: {}", line.trim()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "a plural written out after a count (use plural):\n{}", bad.join("\n"));
}

/// Hunt 3 left `(s)` in the lines about locked points, the Restore list,
/// the `forms.rs` dialogs, alignment best fit and the LandXML pick (and
/// some forty more it had not met). No text the plugin writes counts with
/// `(s)`, `(es)` or `(ies)` any more: a count goes through `plural`, and a
/// word with no count before it through `one_or`.
#[test]
fn no_text_counts_with_s_in_brackets() {
    let mut bad = vec![];
    for (at, line) in code_lines() {
        for tail in ["(s)", "(es)", "(ies)"] {
            for (i, _) in line.match_indices(tail) {
                let in_text = line[..i].matches('"').count() % 2 == 1;
                if in_text && line[..i].ends_with(|c: char| c.is_ascii_lowercase()) {
                    bad.push(format!("{at}: {}", line.trim()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "a count written with (s) (use plural or one_or):\n{}", bad.join("\n"));
}

/// The locked-point lines of the same item, one point and several.
#[test]
fn locked_points_are_named_in_words() {
    let p = project("hunt4-locked");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_POINTLOCK ON POINTS=1"));
    let refused = |host: &mut TestHost, line: &str| {
        host.errors.clear();
        with_config(&p, || dispatch(host, line));
        assert_eq!(host.errors.len(), 1, "{line}: {:?} / {:?}", host.errors, host.infos.last());
        host.errors.remove(0)
    };
    let one = refused(&mut host, "RD_POINTDEL 1");
    assert!(one.contains("Point 1 is locked; nothing was changed. Unlock it with"), "{one}");
    with_config(&p, || dispatch(&mut host, "RD_POINTLOCK ON POINTS=2"));
    let two = refused(&mut host, "RD_POINTDEL 1-2");
    assert!(two.contains("Points 1-2 are locked; nothing was changed. Unlock them with"), "{two}");
    host.infos.clear();
    with_config(&p, || dispatch(&mut host, "RD_POINTDEL 1-3"));
    let all = host.infos.join("\n");
    assert!(all.contains("Points 1-2 are locked and were skipped. Unlock them with"), "{all}");
    discard(&p);
}

/// What `line` printed (info lines), having gone through.
fn said(p: &Project, host: &mut TestHost, line: &str) -> String {
    host.infos.clear();
    host.errors.clear();
    with_config(p, || dispatch(host, line));
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
    host.infos.join("\n")
}

/// Hunt 3: `RD_RPTPIPES` on results that are out of date said so on its
/// HTML page only. The CSV and the result line say it too, and neither
/// says anything while the results are current.
#[test]
fn a_pipe_report_of_stale_results_says_so_in_the_csv_and_on_the_command_line() {
    let p = project("hunt4-rptpipes");
    let mut host = TestHost::new();
    for line in ["RD_POINTADD AT=500,500;600,500;500,600;600,600 Z=50 GROUP=Yard", "RD_SURFCREATE Yard GROUP=Yard", "RD_PIPENET Storm_1 SURF=Yard AT=520,520;560,560;590,590", "RD_PIPERUN Storm_1"] {
        said(&p, &mut host, line);
    }
    let csv = || std::fs::read_to_string(p.dir.join("reports").join("Storm 1_Pipes.csv")).unwrap_or_else(|e| panic!("{e}: {:?}", std::fs::read_dir(p.dir.join("reports")).map(|d| d.flatten().map(|f| f.file_name()).collect::<Vec<_>>())));
    let fresh = said(&p, &mut host, "RD_RPTPIPES Storm_1");
    assert!(fresh.contains("Pipe Network Pipes (2 rows)") && !fresh.contains("OUT OF DATE"), "{fresh}");
    assert!(!csv().contains("OUT OF DATE"), "{}", csv());
    // A rim changed since the run: the saved results are out of date.
    said(&p, &mut host, "RD_STRUCTEDIT Storm_1 S1 SUMP=0.75");
    let stale = said(&p, &mut host, "RD_RPTPIPES Storm_1");
    assert!(stale.contains(".html. Results OUT OF DATE: the surface or the network changed since; press ") && stale.contains(" again.") && !stale.contains("RD_PIPERUN"), "{stale}");
    let text = csv();
    assert!(text.contains("\n\n\"Status: OUT OF DATE: the surface or the network changed since; run RD_PIPERUN again\"\n"), "{text}");
    assert!(text.starts_with("Pipe,From,To,"), "the headings stay the first line: {text}");
    let html = std::fs::read_to_string(p.dir.join("reports").join("Storm 1_Pipes.html")).unwrap();
    assert!(html.contains("OUT OF DATE"), "the page said it already");
    discard(&p);
}

/// Hunt 3: a pipe network far from its `ALIGN=` alignment draws nothing in
/// that alignment's profile view, yet the result line said `1 profile view
/// redrawn` and no more. It now says that nothing of the network falls in
/// the view, and how far off it is.
#[test]
fn a_network_far_from_its_alignment_says_nothing_of_it_is_in_the_view() {
    let p = project("hunt4-far-network");
    let mut host = TestHost::new();
    for line in ["RD_POINTADD AT=90500,90500;90600,90500;90500,90600;90600,90600 Z=50 GROUP=Far", "RD_SURFCREATE Far GROUP=Far", "RD_PROFILEVIEW Main_Road AT=900,500 NAME=V1"] {
        said(&p, &mut host, line);
    }
    let made = said(&p, &mut host, "RD_PIPENET Storm_1 SURF=Far ALIGN=Main_Road AT=90520,90520;90560,90560;90590,90590");
    assert!(made.contains("redrawn 1 profile view") && made.contains("; nothing of it falls in profile view 'V1' (it lies past the ends of the alignment, ") && made.contains(" m from it at the nearest structure (S"), "{made}");
    let drawn = said(&p, &mut host, "RD_PIPEDRAW Storm_1");
    assert!(drawn.contains("1 profile view") && drawn.contains("Of 'Storm 1', nothing of it falls in profile view 'V1' (it lies past the ends of the alignment"), "{drawn}");
    discard(&p);
}
