// SPDX-License-Identifier: GPL-3.0-or-later
//! The bare parcel dialogs on a synthetic project (alignment "Main Road"
//! running north along x = 0 for 200 m): each page, the refusals that
//! reopen the dialog, the typed line OK dispatches, and that line run
//! through the fake host. No window opens.

use super::*;
use super::super::super::profiles_hunt::{hunt_project, with_config, TestHost};
use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex};
use ocs_plugin_api::host::codec::types::Vector2;

fn run(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) {
    with_config(p, || f(host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
}

fn poly(host: &mut TestHost, x0: f64, y0: f64, x1: f64, y1: f64) -> Handle {
    let mut lw = LwPolyline::new();
    for q in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(q[0], q[1]), 0.0));
    }
    lw.is_closed = true;
    host.add_entity(EntityType::LwPolyline(lw))
}

fn values(v: Vec<(&str, DialogValue)>) -> Values {
    v.into_iter().map(|(k, x)| (k.to_owned(), x)).collect()
}

fn c(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn t(s: &str) -> DialogValue {
    DialogValue::Text(s.into())
}

fn submit(d: &mut dyn InteractiveCommand, v: Vec<(&str, DialogValue)>) -> CommandStep {
    d.on_dialog_response(DialogResponse::Submitted(values(v)))
}

fn line(s: CommandStep) -> String {
    match s {
        CommandStep::Dispatch(l) => l,
        _ => panic!("no dispatch"),
    }
}

/// Dispatch `l` (`RD_<CMD> args`) to `f`.
fn dispatch(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), cmd: &str, l: &str) {
    run(p, host, f, l.strip_prefix(cmd).unwrap().trim());
}

#[test]
fn bare_commands_open_their_dialogs_or_say_why_not() {
    let p = hunt_project("parcel-dlg-bare", 200.0, false, 100.0);
    let mut host = TestHost::new();
    run(&p, &mut host, parcel_cmd, "");
    assert_eq!(host.interactive, 1);
    assert!(host.started[0].modal_dialog().is_some());
    // No parcels yet: the subdivide and report dialogs refuse.
    with_config(&p, || parcel_sub(&mut host, ""));
    assert!(host.errors.pop().unwrap().contains("no lots"));
    with_config(&p, || parcel_report(&mut host, ""));
    assert!(host.errors.pop().unwrap().contains("no parcels"));
    assert_eq!(host.interactive, 1);
}

#[test]
fn parcel_dialog_selects_after_ok_and_makes_a_right_of_way() {
    let p = hunt_project("parcel-dlg-make", 200.0, false, 100.0);
    let mut host = TestHost::new();
    let a = poly(&mut host, 0.0, 0.0, 40.0, 100.0);
    let mut d = ParcelDialog::new(&p);
    assert_eq!((d.sites.len(), d.site, d.new_site.as_str()), (0, 0, "Site 1"));
    // A name the line can't carry reopens page 1 with the message.
    let s = submit(&mut d, vec![("method", c(0)), ("site", c(0)), ("newsite", t("Las_Flores")), ("name", t("")), ("use", t("")), ("desc", t(""))]);
    assert!(matches!(s, CommandStep::NeedPoint));
    assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);
    assert!(d.modal_dialog().is_some() && d.stage == Stage::Form);
    // OK: the dialog closes and owns the selection; Enter makes them.
    submit(&mut d, vec![("method", c(0)), ("site", c(0)), ("newsite", t("Las Flores")), ("name", t("")), ("use", t("Residential")), ("desc", t(""))]);
    assert!(d.error.is_none() && d.stage == Stage::Pick && d.modal_dialog().is_none());
    assert!(d.is_selection_gathering());
    assert!(d.prompt().contains("Select closed polylines"));
    d.on_selection_complete(vec![a]);
    let l = line(d.on_enter());
    assert_eq!(l, format!("RD_PARCEL POLY={:X} SITE=Las_Flores USE=Residential", u64::from(a)));
    assert!(matches!(d.on_enter(), CommandStep::Done));
    dispatch(&p, &mut host, parcel_cmd, "RD_PARCEL", &l);
    let site = parcel::find_site(&p.dir, "Las Flores").unwrap();
    assert_eq!(site.parcels.len(), 1);
    assert_eq!(site.parcels[0].use_, "Residential");
    // An empty selection cancels.
    let mut d = ParcelDialog::new(&p);
    submit(&mut d, vec![("method", c(1)), ("site", c(0)), ("newsite", t("")), ("name", t("")), ("use", t("")), ("desc", t(""))]);
    assert!(matches!(d.on_enter(), CommandStep::Cancel));
    // Right of way: page 2, a bad width reopens it, then the line.
    let mut d = ParcelDialog::new(&p);
    assert_eq!(d.sites, ["Las Flores"]);
    submit(&mut d, vec![("method", c(2)), ("site", c(0)), ("newsite", t("")), ("name", t("")), ("use", t("")), ("desc", t(""))]);
    assert_eq!((d.page, d.stage), (2, Stage::Form));
    submit(&mut d, vec![("align", c(0)), ("left", t("-3")), ("right", t("10")), ("from", t("")), ("to", t("")), ("back", DialogValue::Bool(false))]);
    assert!(d.error.as_deref().unwrap().contains("LEFT=-3"), "{:?}", d.error);
    assert_eq!(d.page, 2);
    let l = line(submit(&mut d, vec![("align", c(0)), ("left", t("10")), ("right", t("10")), ("from", t("0+000")), ("to", t("0+150")), ("back", DialogValue::Bool(false))]));
    assert_eq!(l, "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 FROM=0+000 TO=0+150 SITE=Las_Flores");
    dispatch(&p, &mut host, parcel_cmd, "RD_PARCEL", &l);
    let site = parcel::find_site(&p.dir, "Las Flores").unwrap();
    assert!(site.parcels.iter().any(|q| q.kind == Kind::Row), "{:?}", site.parcels);
    // Back returns to page 1.
    let mut d = ParcelDialog::new(&p);
    submit(&mut d, vec![("method", c(2)), ("site", c(0)), ("newsite", t("")), ("name", t("")), ("use", t("")), ("desc", t(""))]);
    submit(&mut d, vec![("back", DialogValue::Bool(true))]);
    assert_eq!(d.page, 1);
    // Cancel ends it.
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
}

#[test]
fn sub_dialog_dry_runs_the_layout_before_dispatching() {
    let p = hunt_project("parcel-dlg-sub", 200.0, false, 100.0);
    let mut host = TestHost::new();
    let a = poly(&mut host, 0.0, 0.0, 40.0, 100.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={:X}", u64::from(a)));
    let mut d = SubDialog::new(&p).unwrap();
    assert_eq!(d.lots.len(), 1);
    assert!(d.lots[0].2.contains("Lot 1 (4000.00 m²)"), "{:?}", d.lots);
    submit(&mut d, vec![("lot", c(0)), ("method", c(0))]);
    assert_eq!(d.page, 2);
    let page2 = |area: &str, along: usize| {
        vec![
            ("area", t(area)),
            ("minarea", t("")),
            ("frontage", t("")),
            ("setback", t("")),
            ("auto", DialogValue::Bool(true)),
            ("remainder", c(0)),
            ("angle", t("90")),
            ("along", c(along)),
            ("use", t("")),
            ("back", DialogValue::Bool(false)),
        ]
    };
    // No area: the command's own message, the page again.
    submit(&mut d, page2("", 1));
    assert!(d.error.as_deref().unwrap().contains("AREA="), "{:?}", d.error);
    // Frontage along the site's right of way: there is none, so the dry
    // run refuses before anything is dispatched.
    submit(&mut d, page2("1000", 0));
    assert!(d.error.is_some() && d.modal_dialog().is_some());
    // Along the alignment (the parcel's west edge): four lots of 1000 m².
    let l = line(submit(&mut d, page2("1000", 1)));
    assert_eq!(l, "RD_PARCELSUB SLIDE AREA=1000 REMAINDER=LAST ANGLE=90 ALIGN=Main_Road AUTO PARCEL=1 SITE=Site_1");
    assert!(d.modal_dialog().is_none());
    dispatch(&p, &mut host, parcel_sub, "RD_PARCELSUB", &l);
    let site = parcel::find_site(&p.dir, "").unwrap();
    assert_eq!(site.parcels.len(), 4);
    // Free form: a line through A at a bearing.
    let mut d = SubDialog::new(&p).unwrap();
    submit(&mut d, vec![("lot", c(0)), ("method", c(3))]);
    let free = |b: &str, brg: &str| vec![("a", t("20,0.5")), ("b", t(b)), ("bearing", t(brg)), ("use", t("Park")), ("back", DialogValue::Bool(false))];
    submit(&mut d, free("20,10", "N0E"));
    assert!(d.error.as_deref().unwrap().contains("not both"));
    let l = line(submit(&mut d, free("", "N0E")));
    assert!(l.starts_with("RD_PARCELSUB FREE A=20,0.5 BEARING=N0E USE=Park PARCEL="), "{l}");
    dispatch(&p, &mut host, parcel_sub, "RD_PARCELSUB", &l);
    assert_eq!(parcel::find_site(&p.dir, "").unwrap().parcels.len(), 5);
}

#[test]
fn report_dialog_builds_the_typed_line() {
    let p = hunt_project("parcel-dlg-rpt", 200.0, false, 100.0);
    let mut host = TestHost::new();
    let a = poly(&mut host, 0.0, 0.0, 40.0, 100.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={:X} NAME=Corner_Lot", u64::from(a)));
    let mut d = ReportDialog::new(&p).unwrap();
    let v = |parcel: &str| vec![("kind", c(3)), ("site", c(0)), ("parcel", t(parcel)), ("lang", c(1)), ("align", c(1)), ("out", c(1))];
    submit(&mut d, v("Nowhere"));
    assert!(d.error.as_deref().unwrap().contains("no parcel 'Nowhere'"), "{:?}", d.error);
    let l = line(submit(&mut d, v("Corner Lot")));
    assert_eq!(l, "RD_PARCELREPORT LEGAL PARCEL=1 LANG=es ALIGN=Main_Road OUT=csv");
    dispatch(&p, &mut host, parcel_report, "RD_PARCELREPORT", &l);
    assert!(p.dir.join("reports").join("Site 1_Legal_es_1.csv").is_file() || std::fs::read_dir(p.dir.join("reports")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("Legal_es_1")));
    // All three for all sites: no SITE= needed.
    let mut d = ReportDialog::new(&p).unwrap();
    let l = line(submit(&mut d, vec![("kind", c(0)), ("site", c(0)), ("parcel", t("")), ("lang", c(0)), ("align", c(0)), ("out", c(0))]));
    assert_eq!(l, "RD_PARCELREPORT * LANG=en OUT=both");
    dispatch(&p, &mut host, parcel_report, "RD_PARCELREPORT", &l);
    // One kind, no site: every site.
    run(&p, &mut host, parcel_report, "AREA");
}
