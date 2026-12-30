// SPDX-License-Identifier: GPL-3.0-or-later
//! The Report Creator's commands: `RD_REPORTCREATE` opens its window
//! (`civil-editor --reports`), and `RD_REPORTRUN` runs a saved template
//! (`reports/templates/<name>.json`, [`civil_engine::report_creator`])
//! from the command line, writing CSV and HTML like every report and
//! optionally drawing it as a table.

use super::*;

use civil_engine::report_creator::{self as rc, sources::ObjectKind};

use crate::rptout::{self, Output};

/// `RD_REPORTRUN`'s typed options.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RunArgs {
    pub(super) name: String,
    pub(super) out: Output,
    pub(super) table: bool,
    pub(super) at: Option<[f64; 2]>,
}

fn point_value(v: &str) -> Option<[f64; 2]> {
    let (x, y) = v.split_once(':').or_else(|| v.split_once(','))?;
    let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

/// `<template> [CSV|HTML|BOTH] [OUT=…] [TABLE|TABLE=yes] [AT=x,y|AT=x:y]`:
/// the words that are not options name the template.
pub(super) fn run_args(args: &str) -> Result<RunArgs, String> {
    let mut words = Vec::new();
    let (mut out, mut table, mut at) = (Output::Both, false, None);
    for w in args.split_whitespace() {
        let up = w.to_ascii_uppercase();
        match up.as_str() {
            "CSV" | "HTML" | "BOTH" => out = Output::parse(w)?,
            "TABLE" => table = true,
            _ if up.starts_with("OUT=") => out = Output::parse(&w[4..])?,
            _ if up.starts_with("TABLE=") => {
                table = match up[6..].as_ref() {
                    "YES" | "Y" | "1" | "ON" | "TRUE" => true,
                    "NO" | "N" | "0" | "OFF" | "FALSE" => false,
                    _ => return Err(format!("{w}: TABLE=yes or TABLE=no")),
                }
            }
            _ if up.starts_with("AT=") => {
                at = Some(point_value(&w[3..]).ok_or_else(|| format!("{w}: give the table corner as AT=x,y"))?);
                table = true;
            }
            _ if w.contains('=') => return Err(format!("Unknown option '{w}' (CSV, HTML, BOTH, OUT=, TABLE, AT=x,y)")),
            _ => words.push(w),
        }
    }
    let name = words.join(" ");
    if name.is_empty() {
        return Err("Name the report template: RD_REPORTRUN <template> [CSV|HTML|BOTH] [TABLE AT=x,y]".into());
    }
    Ok(RunArgs { name, out, table, at })
}

/// The report header's station format: the template's alignment's, else
/// the project's.
fn meta_for(p: &Project, t: &rc::Template) -> civil_engine::report_sources::Meta {
    let align = match t.source.object() {
        ObjectKind::Alignment => t.params.object.clone().filter(|o| !o.trim().is_empty()),
        _ => None,
    };
    rptout::meta(p, align.as_deref())
}

/// Template `name` of the project, run in full: its real name and the
/// report, or why not.
pub(super) fn build_saved(p: &Project, name: &str) -> Result<(String, civil_engine::report::Report), String> {
    let (real, t) = rc::load_template(&p.dir, name)?;
    let set = rc::sources::load(&p.core(), t.source, &t.params).map_err(|e| format!("Template '{real}': {e}"))?;
    let ran = rc::run(&t, &set, &meta_for(p, &t), None);
    ran.check(&t).map_err(|e| format!("Template '{real}': {e}"))?;
    let mut report = ran.report;
    report.header.insert(1, ("Template".into(), real.clone()));
    Ok((real, report))
}

/// `RD_REPORTRUN <template> [CSV|HTML|BOTH] [TABLE AT=x,y]`: run a saved
/// report template. Bare, the RD_REPORTS dialog on My reports.
pub fn report_run(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(super::rpt::ReportsDialog::mine(&p))));
            return Ok(());
        }
        let a = run_args(args)?;
        let (name, r) = build_saved(&p, &a.name)?;
        if a.table && a.at.is_none() {
            host.start_interactive(crate::commands::polished(Box::new(super::rpt::PickTableCorner { line: format!("RD_REPORTRUN {}", args.trim()) })));
            return Ok(());
        }
        let w = rptout::write(&p, &name, &r, a.out)?;
        let mut msg = format!("Civil-OCS: {} ({} rows): {}.", r.title, r.len(), w.text());
        if let Some(at) = a.at.filter(|_| a.table) {
            host.push_undo(&undo_cmd("RD_REPORTRUN"));
            draw::ensure_layers(host);
            let tag = Tag::bare("RPT", &format!("Template {name}"));
            draw::erase_tagged(host, &[rptout::LAYER_REPORT_TABLE], &tag);
            let n = draw::add_tagged(host, rptout::table_entities(&r, at, p.label_set().text_height), &tag);
            host.bump_geometry();
            host.set_dirty();
            msg.push_str(&format!(" Table drawn at {:.3}, {:.3} ({n_entities}).", at[0], at[1], n_entities = plural(n, "entity")));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// `RD_REPORTCREATE [template]`: open the Report Creator window on the
/// project (a first visit writes the example templates). A template name
/// opens it at once; a new name starts a new template of that name.
pub fn report_create(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let written = rc::write_examples_once(&p.dir)?;
        let open = match args.trim() {
            "" => None,
            n => Some(rc::load_template(&p.dir, n).map(|(real, _)| real).unwrap_or_else(|_| n.to_owned())),
        };
        if !written.is_empty() {
            host.push_output(&format!("  Example templates written to {}: {}", rc::templates_dir(&p.dir).display(), written.join(", ")));
        }
        let program = super::alignment::editor_program();
        let mut line = format!("{} --reports --project {}", program.display(), p.dir.display());
        if let Some(o) = &open {
            line.push_str(&format!(" --open '{o}'"));
        }
        if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
            host.push_output(&format!("  (not opened: CIVIL_NO_OPEN) {line}"));
            return Ok(());
        }
        super::alignment::check_editor(&program)?;
        match reports_window_command(&program, &p.dir, open.as_deref()).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                host.push_info("Civil-OCS: opened the Report Creator.");
                Ok(())
            }
            Err(e) => Err(format!("Cannot start the Report Creator ({}): {e}", program.display())),
        }
    });
}

/// `civil-editor --reports --project <dir> [--open <template>]`, detached,
/// with the AppImage's environment cleared.
fn reports_window_command(program: &std::path::Path, project: &std::path::Path, open: Option<&str>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg("--reports").arg("--project").arg(project);
    if let Some(o) = open {
        cmd.arg("--open").arg(o);
    }
    for var in super::alignment::APPIMAGE_ENV {
        cmd.env_remove(var);
    }
    super::alignment::detach(&mut cmd);
    cmd
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
    use super::*;
    use civil_engine::report::Agg;
    use civil_engine::report_creator::sources::{Format, SourceKind};
    use civil_engine::report_creator::{ColumnDef, Filter, FilterOp, Template};

    fn run(p: &Project, host: &mut TestHost, line: &str) {
        let (verb, args) = line.split_once(' ').unwrap_or((line, ""));
        with_config(p, || match verb {
            "RD_REPORTRUN" => report_run(host, args),
            "RD_REPORTCREATE" => report_create(host, args),
            other => panic!("{other}"),
        });
    }

    fn read(p: &Project, file: &str) -> String {
        std::fs::read_to_string(p.dir.join("reports").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
    }

    #[test]
    fn typed_options() {
        let a = run_args("Big  report HTML TABLE AT=10,20").unwrap();
        assert_eq!(a, RunArgs { name: "Big report".into(), out: Output::Html, table: true, at: Some([10.0, 20.0]) });
        let a = run_args("x OUT=csv TABLE=yes AT=1:2").unwrap();
        assert_eq!((a.out, a.table, a.at), (Output::Csv, true, Some([1.0, 2.0])));
        assert_eq!(run_args("x").unwrap(), RunArgs { name: "x".into(), out: Output::Both, table: false, at: None });
        assert!(run_args("").unwrap_err().contains("Name the report template"));
        assert!(run_args("x AT=1").unwrap_err().contains("AT=x,y"));
        assert!(run_args("x FOO=1").unwrap_err().contains("Unknown option"));
        assert!(run_args("x OUT=pdf").is_err());
    }

    /// A template on the hunt project's alignment: every 25 m, station,
    /// easting and an expression, totals of the expression.
    fn save_stations(p: &Project) {
        let mut t = Template::new("Main stations", SourceKind::AlignmentStations);
        t.params.object = Some("Main_Road".into());
        t.params.step = Some(25.0);
        t.params.to = Some(50.0);
        t.columns = vec![
            ColumnDef::field("Station", "Station"),
            ColumnDef::field("N", "Northing"),
            ColumnDef::expr("N/10", "Northing / 10").with_format(Format::Number, Some(1)).with_total(Agg::Sum),
        ];
        t.filters = vec![Filter { field: "Element".into(), op: FilterOp::Eq, value: "Line".into() }];
        t.totals = true;
        rc::save_template(&p.dir, "Main stations", &t).unwrap();
    }

    #[test]
    fn report_run_writes_csv_html_and_draws_a_table() {
        let p = hunt_project("rc-run", 100.0, false, 10.0);
        save_stations(&p);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTRUN main_stations");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let csv = read(&p, "Main stations.csv");
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "Station,N (m),N/10");
        // The hunt alignment runs north from N 0: 0, 25 and 50 (TO=), then
        // the total of N/10.
        assert_eq!(&lines[1..5], ["0+000.00,0.000,0.0", "0+025.00,25.000,2.5", "0+050.00,50.000,5.0", "Total,,7.5"], "{csv}");
        let html = read(&p, "Main stations.html");
        assert!(html.contains("<h1>Main stations</h1>") && html.contains("<td>Main stations</td>"), "the Template header line");
        let msg = host.infos.last().unwrap();
        assert!(msg.starts_with("Civil-OCS: Main stations (3 rows): CSV "), "{msg}");

        // CSV only, then a table at a corner.
        std::fs::remove_file(p.dir.join("reports").join("Main stations.html")).unwrap();
        run(&p, &mut host, "RD_REPORTRUN Main stations CSV TABLE AT=100,200");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(!p.dir.join("reports").join("Main stations.html").exists());
        assert!(host.on_layer(crate::rptout::LAYER_REPORT_TABLE).len() > 10);
        assert_eq!(host.undo.last().map(String::as_str), Some("Draw report table"));
        assert!(host.infos.last().unwrap().contains("Table drawn at 100.000, 200.000"));

        // TABLE with no corner picks it first; the pick dispatches once.
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTRUN Main stations TABLE");
        assert_eq!(host.interactive, 1);
        let step = host.started[0].on_point([5.0, 6.0, 0.0]);
        assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_REPORTRUN Main stations TABLE AT=5:6"), "{step:?}");
        assert!(run_args("Main stations TABLE AT=5:6").is_ok(), "the dispatched line reads back");
    }

    #[test]
    fn report_run_refusals_name_the_column() {
        let p = hunt_project("rc-run-bad", 100.0, false, 10.0);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTRUN nothing");
        assert!(host.errors.last().unwrap().contains("has none yet"), "{:?}", host.errors);
        let mut t = Template::new("Bad", SourceKind::Alignments);
        t.columns = vec![ColumnDef::field("Name", "Name"), ColumnDef::expr("Twice", "Length * ")];
        rc::save_template(&p.dir, "Bad", &t).unwrap();
        run(&p, &mut host, "RD_REPORTRUN Bad");
        assert_eq!(host.errors.last().unwrap(), "Civil-OCS: Template 'Bad': column 2 'Twice': the expression ends too soon");
        assert!(!p.dir.join("reports").join("Bad.csv").exists());
        // Bare: the reports dialog on My reports.
        run(&p, &mut host, "RD_REPORTRUN");
        assert_eq!(host.interactive, 1);
        let d = host.started[0].modal_dialog().unwrap();
        assert!(d.title.contains("Reports"));
    }

    #[test]
    fn report_create_writes_the_examples_once_and_names_the_window() {
        let p = hunt_project("rc-create", 100.0, false, 10.0);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTCREATE");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let out = host.infos.join("\n");
        assert!(out.contains("Example templates written to") && out.contains("--reports --project"), "{out}");
        assert_eq!(rc::template_names(&p.dir).len(), 4);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTCREATE example_-_points_near_alignment");
        let out = host.infos.join("\n");
        assert!(!out.contains("Example templates written"), "{out}");
        assert!(out.contains("--open 'Example - Points near alignment'"), "{out}");
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_REPORTCREATE Brand new");
        assert!(host.infos.join("\n").contains("--open 'Brand new'"));
    }
}
