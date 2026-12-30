// SPDX-License-Identifier: GPL-3.0-or-later
//! RD_RIVER / RD_RIVERRUN at the command level on a synthetic project
//! (a straight trapezoidal channel cut in a planar TIN): typed options,
//! the files, the drawn floodplain, out-of-date marking, the reports and
//! the page dialog. Everything runs through the fake host; no window opens.

use super::*;
use super::super::profiles_hunt::{with_config, TestHost};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use std::collections::HashMap;

const S0: f64 = 0.002;
const N: f64 = 0.035;
const COLS: [f64; 6] = [-25.0, -20.0, -2.0, 2.0, 20.0, 25.0];

/// Ground offset `o` m from the centreline: a 4 m bed with 1:1 sides.
fn trapezoid(o: f64) -> f64 {
    (o.abs() - 2.0).max(0.0)
}

fn surface(s0: f64) -> SurfaceData {
    let mut pts = Vec::new();
    let mut s = -25.0;
    while s <= 225.0 + 1e-9 {
        for &o in &COLS {
            pts.push((Point::new(-o, s), 100.0 - s0 * s + trapezoid(o)));
        }
        s += 25.0;
    }
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// Alignment "River" 200 m east (stations grow downstream), surface "EG",
/// sample line group "XS" every 25 m, 20 m each side.
fn river_project(tag: &str) -> Project {
    let p = crate::project::tests::temp_project(tag);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 200.0), None)];
    p.save_alignment(&AlignmentData { name: Some("River".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_surface(&surface(S0)).unwrap();
    let mut g = civil_engine::section::SampleLines::new("XS", "River");
    g.inc_tangent = 25.0;
    p.save_sample_group(&g).unwrap();
    p
}

fn river(p: &Project, host: &mut TestHost, args: &str) {
    with_config(p, || river_cmd(host, args));
}

fn run(p: &Project, host: &mut TestHost, args: &str) {
    with_config(p, || river_run(host, args));
}

fn opts(line: &str) -> Vec<(String, String)> {
    split_args(line).0
}

/// Normal depth of the trapezoid by Manning, solved here by bisection.
fn normal_depth(q: f64) -> f64 {
    let qn = |y: f64| {
        let a = (4.0 + y) * y;
        let per = 4.0 + 2.0 * y * 2f64.sqrt();
        a * (a / per).powf(2.0 / 3.0) * S0.sqrt() / N
    };
    let (mut lo, mut hi) = (1e-6, 10.0);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if qn(mid) < q { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

#[test]
fn typed_options_set_the_model_and_refuse_bad_values() {
    let mut m = RiverModel::default();
    let said = apply_options(
        &mut m,
        &opts("ALIGN=Main_Road GROUP=XS SURF=EG STATIONING=upstream REGIME=mixed N=0.05,0.03,0.05 CC=0.2 CE=0.4 UP=CRITICAL DOWN=WS:101.5 FLOW=2yr:40,100yr:150 QCHANGE=100yr:0+050:180 PFDOWN=100yr,NORMAL:0.004 FLOODSTEP=10 LABELS=yes XS=0+025 BANKS=-6,6 N=0.06,0.04,0.06 LENGTHS=24,25,26 INEFFL=-15,103 LEVEER=12,104 NCHANGES=-10:0.08,10:0.07"),
    )
    .unwrap();
    assert!(!said.is_empty());
    assert_eq!((m.alignment.as_str(), m.group.as_str(), m.surface.as_str()), ("Main Road", "XS", "EG"));
    assert_eq!((m.stationing, m.regime), (Stationing::Upstream, RiverRegime::Mixed));
    assert_eq!(m.n, [0.05, 0.03, 0.05]);
    assert_eq!((m.contraction, m.expansion, m.flood_step, m.flood_labels), (0.2, 0.4, 10.0, true));
    assert_eq!((m.upstream, m.downstream), (Bc::Critical, Bc::KnownWs { ws: 101.5 }));
    assert_eq!(m.profiles.len(), 2);
    let big = &m.profiles[1];
    assert_eq!((big.name.as_str(), big.q, big.changes.len()), ("100yr", 150.0, 1));
    assert_eq!((big.changes[0].station, big.changes[0].q), (50.0, 180.0));
    assert_eq!(big.downstream, Some(Bc::Normal { slope: Some(0.004) }));
    let x = m.setting(25.0).expect("XS 0+025");
    assert_eq!((x.banks, x.n, x.lengths), (Some([-6.0, 6.0]), Some([0.06, 0.04, 0.06]), Some([24.0, 25.0, 26.0])));
    assert_eq!((x.ineffective, x.levees), ([Some([-15.0, 103.0]), None], [None, Some([12.0, 104.0])]));
    assert_eq!(x.n_changes, vec![[-10.0, 0.08], [10.0, 0.07]]);
    // CLEAR puts the section back; an unused setting is tidied away.
    apply_options(&mut m, &opts("XS=0+025 CLEAR=yes")).unwrap();
    assert!(m.setting(25.0).is_none());

    for (bad, why) in [
        ("N=0.05,0.03", "3 numbers"),
        ("CC=2", "from 0 to 1"),
        ("FLOW=abc", "name:Q"),
        ("FLOW=a:-1", "above 0"),
        ("QCHANGE=nope:0+010:5", "nope"),
        ("FLOODSTEP=0", "above 0"),
        ("WHAT=1", "Unknown option"),
        ("XS=0+025 COLOUR=red", "Unknown cross section option"),
        ("XS=0+025 LENGTHS=1,-2,3", "0 or more"),
        ("XS=0+025 NCHANGES=1:2", "between 0 and 1"),
        ("DOWN=SOMEWHERE", ""),
        ("REGIME=wavy", ""),
    ] {
        let mut m = RiverModel::default();
        m.profiles = vec![FlowProfile::new("PF 1", 10.0)];
        let e = apply_options(&mut m, &opts(bad)).expect_err(bad);
        assert!(e.contains(why), "{bad}: {e}");
    }
}

#[test]
fn river_run_matches_normal_depth_writes_files_and_draws_the_floodplain() {
    let p = river_project("river-run");
    let mut host = TestHost::new();
    river(&p, &mut host, &format!("Creek GROUP=XS FLOW=Low:5,High:15 N={N},{N},{N} CC=0 CE=0 DOWN=NORMAL"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|i| i.contains("river 'Creek' made (9 cross sections, 2 flow profiles)")), "{:?}", host.infos);
    let model = civil_engine::hydraulics::river::model_path(&p.dir, "Creek");
    assert!(model.is_file());

    host.infos.clear();
    river(&p, &mut host, "LIST");
    assert!(host.infos.iter().any(|i| i.contains("Creek (not computed)")), "{:?}", host.infos);

    host.infos.clear();
    run(&p, &mut host, "creek");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, vec!["Compute River".to_owned()]);
    assert!(host.infos.iter().any(|i| i.contains("river 'Creek' computed (2 profiles)")), "{:?}", host.infos);
    for f in ["Creek_RiverProfile.csv", "Creek_RiverProfile.html", "Creek_RiverXS.csv", "Creek_RiverXS.html"] {
        assert!(p.dir.join("reports").join(f).is_file(), "{f}");
    }
    let r = river::load_results(&p.dir, "Creek").expect("results saved");
    assert_eq!(r.profiles.len(), 2);
    // A uniform channel with a normal-depth boundary: normal depth all the way.
    for (pf, q) in r.profiles.iter().zip([5.0, 15.0]) {
        assert!(pf.error.is_none(), "{:?}", pf.error);
        assert_eq!(pf.xs.len(), 9);
        let yn = normal_depth(q);
        for x in &pf.xs {
            let bed = 100.0 - S0 * x.station;
            assert!((x.min_el - bed).abs() < 1e-6, "{} bed {}", x.station, x.min_el);
            assert!((x.ws - bed - yn).abs() < 0.01, "{} {}: depth {} vs normal {yn}", pf.name, x.station, x.ws - bed);
            // The water's edges sit on the 1:1 sides.
            assert!((x.edges[1] - (2.0 + yn)).abs() < 0.02 && (x.edges[0] + 2.0 + yn).abs() < 0.02, "{:?}", x.edges);
        }
    }
    // The floodplain: one filled outline per profile, tagged.
    let flood = host.on_layer(crate::rivdraw::LAYER_HYDR_FLOOD).len();
    assert!(flood > 0);
    let tagged = draw::count_tagged(&mut host, &crate::rivdraw::FLOOD_LAYERS, &Tag::bare(crate::rivdraw::TAG_KIND, "Creek"));
    assert_eq!(tagged, flood);

    // Running again replaces the floodplain; FLOOD=no draws none.
    run(&p, &mut host, "Creek");
    assert_eq!(host.on_layer(crate::rivdraw::LAYER_HYDR_FLOOD).len(), flood);
    run(&p, &mut host, "Creek FLOOD=no");
    assert!(host.on_layer(crate::rivdraw::LAYER_HYDR_FLOOD).is_empty());
    run(&p, &mut host, "Creek");

    // Current, then out of date when the surface changes.
    host.infos.clear();
    river(&p, &mut host, "LIST");
    assert!(host.infos.iter().any(|i| i.contains("Creek (current)")), "{:?}", host.infos);
    assert_eq!(river::out_of_date(&p.core(), "Creek"), Some(false));
    p.save_surface(&surface(0.003)).unwrap();
    assert_eq!(river::out_of_date(&p.core(), "Creek"), Some(true));
    host.infos.clear();
    river(&p, &mut host, "LIST");
    assert!(host.infos.iter().any(|i| i.contains("Creek (out of date)")), "{:?}", host.infos);

    // The Reports tab's river reports say so.
    with_config(&p, || super::rpt(&mut host, "RD_RPTRIVERPROFILE", "Creek"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let html = std::fs::read_to_string(p.dir.join("reports").join("Creek_RiverProfile.html")).unwrap();
    assert!(html.contains("OUT OF DATE"), "{html}");
    with_config(&p, || super::rpt(&mut host, "RD_RPTRIVERXS", ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // INFO, then DELETE moves the files and erases the floodplain.
    host.infos.clear();
    river(&p, &mut host, "Creek INFO");
    assert!(host.infos.iter().any(|i| i.contains("river 'Creek'")), "{:?}", host.infos);
    river(&p, &mut host, "creek DELETE");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!model.exists());
    assert!(river::river_names(&p.dir).is_empty());
    assert!(host.on_layer(crate::rivdraw::LAYER_HYDR_FLOOD).is_empty());
}

#[test]
fn bad_lines_are_refused_with_a_reason() {
    let p = river_project("river-bad");
    let mut host = TestHost::new();
    for (line, why) in [
        ("Creek GROUP=Nope FLOW=a:5", "no sample line group 'Nope'"),
        ("Creek SURF=Nope FLOW=a:5", "No surface 'Nope'"),
        ("#1A Creek", "takes no pick"),
        ("Creek INFO", "No river model"),
    ] {
        host.errors.clear();
        river(&p, &mut host, line);
        assert!(host.errors.iter().any(|e| e.contains(why)), "{line}: {:?}", host.errors);
    }
    assert!(river::river_names(&p.dir).is_empty(), "nothing saved");
    host.errors.clear();
    run(&p, &mut host, "");
    assert!(host.errors.iter().any(|e| e.contains("No river models yet")), "{:?}", host.errors);
    host.errors.clear();
    run(&p, &mut host, "Creek WHAT=1");
    assert!(host.errors.iter().any(|e| e.contains("Unknown option")), "{:?}", host.errors);
}

#[test]
fn section_waters_follow_the_results() {
    let p = river_project("river-waters");
    let mut host = TestHost::new();
    river(&p, &mut host, "Creek FLOW=PF:10");
    run(&p, &mut host, "Creek");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let runs = crate::rivdraw::results_on(&p, "river");
    assert_eq!(runs.len(), 1);
    let w = crate::rivdraw::section_waters(&runs, "xs", &[0.0, 25.0, 12.5]);
    assert_eq!((w[0].len(), w[1].len(), w[2].len()), (1, 1, 0));
    assert!(w[1][0].label.starts_with("WS PF "), "{}", w[1][0].label);
    assert!(crate::rivdraw::section_waters(&runs, "other", &[0.0])[0].is_empty());
}

fn submit(d: &mut RiverDialog, values: Vec<(&str, DialogValue)>) -> CommandStep {
    let map: HashMap<String, DialogValue> = values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    d.on_dialog_response(DialogResponse::Submitted(map))
}

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn rows(r: &[&[&str]]) -> DialogValue {
    DialogValue::Table(r.iter().map(|row| row.iter().map(|c| c.to_string()).collect()).collect())
}

#[test]
fn the_page_dialog_saves_and_dispatches_without_a_pick() {
    let p = river_project("river-dialog");
    let mut host = TestHost::new();
    with_config(&p, || river_cmd(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.started.len(), 1, "bare RD_RIVER opens the dialog");

    let mut d = RiverDialog::new(&p).unwrap();
    assert_eq!(d.name, "River 1");
    // Every page has a dialog; none is ticked tables or a pick.
    assert!(d.modal_dialog().is_some());
    assert!(matches!(submit(&mut d, vec![("river", choice(0)), ("name", DialogValue::Text("Creek A".into())), ("align", choice(0)), ("surf", choice(0))]), CommandStep::NeedPoint));
    assert_eq!(d.page, 2);
    // A bad Q stays on the page with the reason.
    submit(&mut d, vec![("group", choice(0)), ("flows", rows(&[&["PF 1", "x", "", ""]]))]);
    assert_eq!(d.page, 2);
    assert!(d.error.as_deref().is_some_and(|e| e.contains("not a number")), "{:?}", d.error);
    submit(
        &mut d,
        vec![
            ("group", choice(0)),
            ("stationing", choice(0)),
            ("regime", choice(0)),
            ("flows", rows(&[&["PF 1", "8", "", "NORMAL"], &["PF 2", "16", "", ""]])),
            ("changes", rows(&[&["PF 2", "0+100", "20"]])),
            ("up", DialogValue::Text("CRITICAL".into())),
            ("down", DialogValue::Text("NORMAL:0.002".into())),
            ("flood", DialogValue::Text("5".into())),
            ("labels", DialogValue::Bool(false)),
        ],
    );
    assert_eq!((d.page, d.error.as_deref()), (3, None));
    assert_eq!(d.stations.len(), 9);
    // Back returns a page.
    submit(&mut d, vec![("back", DialogValue::Bool(true))]);
    assert_eq!(d.page, 2);
    submit(&mut d, vec![]);
    assert_eq!(d.page, 3);
    let mut banks: Vec<Vec<String>> = d.stations.iter().map(|_| vec![String::new(); 6]).collect();
    banks[0] = vec!["0+000".into(), "-3".into(), "3".into(), "0.05".into(), "0.03".into(), "0.05".into()];
    submit(&mut d, vec![("n", DialogValue::Text(format!("{N},{N},{N}"))), ("banks", DialogValue::Table(banks))]);
    assert_eq!((d.page, d.error.as_deref()), (4, None));
    submit(&mut d, vec![("cc", DialogValue::Text("0.1".into())), ("ce", DialogValue::Text("0.3".into()))]);
    assert_eq!(d.page, 5);
    submit(&mut d, vec![]);
    assert_eq!((d.page, d.error.as_deref()), (6, None));
    // The structures page: a table each for culverts and weirs, a column
    // per value (hunt 4: one Options cell took them as typed KEY=value). A
    // bad cell stays with the reason, under the column's heading.
    let def = d.dialog();
    let heads = |id: &str| def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::Table { id: i, headers, .. } if i == id => Some(headers.clone()),
        _ => None,
    });
    assert_eq!(heads("culverts").unwrap()[..6], ["Name", "Station", "Diameter (mm)", "Box span (mm)", "Box rise (mm)", "Barrels"]);
    assert_eq!(heads("weirs").unwrap(), ["Name", "Station", "Crest (m)", "Length (m)", "Type", "C", "Height P (m)", "End contractions"]);
    submit(&mut d, vec![("culverts", rows(&[&["C1", "0+060", "12 00"]]))]);
    assert!(d.error.as_deref().is_some_and(|e| e.contains("'C1': Diameter (mm) '12 00': one value")), "{:?}", d.error);
    submit(&mut d, vec![("culverts", rows(&[&["C1", "0+060", "1200", "", "", "0"]]))]);
    assert!(d.error.as_deref().is_some_and(|e| e.contains("'C1': Barrels '0': a whole number from 1 to 50")), "{:?}", d.error);
    submit(&mut d, vec![("culverts", rows(&[&["C1", "0+060", "1200", "", "", "", "", "99.5"]]))]);
    assert!(d.error.as_deref().is_some_and(|e| e.contains("'C1': give both inverts, or neither")), "{:?}", d.error);
    let step = submit(
        &mut d,
        vec![
            ("culverts", rows(&[&["C1", "0+060", "1200", "", "", "2", "", "", "", "", "", "groove"]])),
            ("weirs", rows(&[&["Weir A", "0+140", "100.2", "4"]])),
            ("run", DialogValue::Bool(true)),
        ],
    );
    match step {
        CommandStep::Dispatch(line) => assert_eq!(line, "RD_RIVERRUN Creek_A"),
        _ => panic!("the last page dispatches the run"),
    }
    let (real, m) = river::load_river(&p.dir, "creek a").unwrap();
    assert_eq!(real, "Creek A");
    assert_eq!(m.profiles.len(), 2);
    assert_eq!(m.profiles[0].downstream, Some(Bc::Normal { slope: None }));
    assert_eq!(m.profiles[1].changes.len(), 1);
    assert_eq!(m.downstream, Bc::Normal { slope: Some(0.002) });
    assert_eq!(m.setting(0.0).and_then(|x| x.banks), Some([-3.0, 3.0]));
    assert_eq!(m.structures.len(), 2);
    assert_eq!((m.structures[0].name.as_str(), m.structures[1].name.as_str()), ("C1", "Weir A"));
    // The culvert as its row was filled: two barrels, a groove inlet.
    assert_eq!(structure_options(&m.structures[0]).split(' ').filter(|w| w.starts_with("D=") || w.starts_with("BARRELS=") || w.starts_with("INLET=")).collect::<Vec<_>>(), ["D=1200", "BARRELS=2", "INLET=groove"]);

    // The dispatched line runs; a second dialog edits the saved river.
    run(&p, &mut host, "Creek_A");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut d = RiverDialog::new(&p).unwrap();
    assert_eq!(d.rivers, vec!["Creek A".to_owned()]);
    submit(&mut d, vec![("river", choice(1))]);
    assert_eq!((d.page, d.name.as_str(), d.model.profiles.len()), (2, "Creek A", 2));
    // A new river may not take a saved name.
    let mut d = RiverDialog::new(&p).unwrap();
    submit(&mut d, vec![("river", choice(0)), ("name", DialogValue::Text("creek a".into()))]);
    assert!(d.error.as_deref().is_some_and(|e| e.contains("exists")), "{:?}", d.error);
    // Cancel closes it.
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
}

#[test]
fn culvert_and_weir_options_parse_round_trip_and_refuse_bad_values() {
    assert_eq!(structure_words("Creek A CULVERT ADD"), Some(("Creek A".into(), true, true)));
    assert_eq!(structure_words("creek weir delete"), Some(("creek".into(), false, false)));
    assert_eq!(structure_words("Creek INFO"), None);
    assert_eq!(structure_words("CULVERT ADD"), Some((String::new(), true, true)));
    let mut m = RiverModel::default();
    let line = add_structure(&mut m, true, &opts("STA=0+060 D=1200 BARRELS=2 LEN=18 INV=99.9,99.8 N=0.024 KE=0.5 INLET=cmp CREST=102 WEIRLEN=30 CW=1.6")).unwrap();
    assert!(line.starts_with("Culvert 'Culvert 1' at 0+060.00: 2 x 1200 mm"), "{line}");
    let StructureKind::Culvert(c) = &m.structures[0].kind else { panic!("a culvert") };
    assert_eq!((c.shape, c.barrels, c.length, c.inv, c.n, c.ke, c.inlet), (PipeShape::Circular { d: 1.2 }, 2, Some(18.0), Some([99.9, 99.8]), 0.024, Some(0.5), InletType::CmpHeadwall));
    assert_eq!(c.road, Some(RoadCrest { crest: 102.0, length: Some(30.0), c: 1.6 }));
    // The dialog's Options cell makes the same culvert again.
    let mut again = RiverModel::default();
    add_structure(&mut again, true, &opts(&format!("NAME=Culvert_1 STA=60 {}", structure_options(&m.structures[0])))).unwrap();
    assert_eq!(again.structures, m.structures);
    // A box, a weir, an edit by name that keeps the rest.
    add_structure(&mut m, true, &opts("NAME=Box STA=80 SPAN=2000 RISE=1500 INLET=wing30")).unwrap();
    add_structure(&mut m, true, &opts("NAME=Box RISE=1800")).unwrap();
    let StructureKind::Culvert(b) = &m.structures[1].kind else { panic!("a box") };
    assert_eq!((b.shape, m.structures[1].station), (PipeShape::Box { span: 2.0, rise: 1.8 }, 80.0));
    add_structure(&mut m, false, &opts("STA=140 CREST=100.2 LEN=4 TYPE=rehbock P=0.5")).unwrap();
    let StructureKind::Weir(w) = &m.structures[2].kind else { panic!("a weir") };
    assert_eq!((w.kind, w.crest, w.length, w.height, m.structures[2].name.as_str()), (WeirKind::SharpRehbock, 100.2, 4.0, Some(0.5), "Weir 1"));
    let mut wm = RiverModel::default();
    add_structure(&mut wm, false, &opts(&format!("STA=140 {}", structure_options(&m.structures[2])))).unwrap();
    assert_eq!(wm.structures[0].kind, m.structures[2].kind);
    for (culvert, bad, why) in [
        (true, "STA=60 D=1200 FOO=1", "Unknown culvert option 'FOO'"),
        (true, "STA=60", "needs its size"),
        (true, "D=1200", "needs its station"),
        (true, "STA=60 D=1200 INLET=round", "INLET=round"),
        (true, "STA=60 D=1200 WEIRLEN=20", "follows CREST="),
        (true, "STA=60 D=1200 BARRELS=0", "1 to 50"),
        (true, "STA=60 SPAN=2000", "SPAN= and RISE="),
        (true, "NAME=Weir_1 D=1200", "is a weir"),
        (false, "STA=60 LEN=3", "CREST="),
        (false, "STA=60 CREST=100 LEN=3 TYPE=v", "broad, rehbock or francis"),
    ] {
        let e = add_structure(&mut m.clone(), culvert, &opts(bad)).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
}

#[test]
fn rd_river_adds_culverts_and_weirs_runs_them_and_reports() {
    let p = river_project("river-struct");
    let mut host = TestHost::new();
    river(&p, &mut host, "Creek FLOW=Q10:10");
    river(&p, &mut host, "Creek CULVERT ADD STA=0+060 D=1000 NAME=C1");
    river(&p, &mut host, "Creek WEIR ADD STA=0+140 CREST=100.0 LEN=4");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("Weir 'Weir 1' at 0+140.00"), "{:?}", host.infos);
    let (_, m) = river::load_river(&p.dir, "Creek").unwrap();
    assert_eq!(m.structures.len(), 2);
    // Off the sections, or into an occupied interval: refused, nothing saved.
    for (bad, why) in [("Creek CULVERT ADD STA=0+300 D=1000", "between two cross sections"), ("Creek WEIR ADD STA=0+070 CREST=100 LEN=4", "same two cross sections"), ("Creek WEIR DELETE NAME=Nope", "No culvert or weir 'Nope'"), ("Nope CULVERT ADD STA=10 D=900", "No river model")] {
        let mut h = TestHost::new();
        river(&p, &mut h, bad);
        assert!(h.errors.last().is_some_and(|e| e.contains(why)), "{bad}: {:?}", h.errors);
    }
    assert_eq!(river::load_river(&p.dir, "Creek").unwrap().1.structures.len(), 2);
    host.infos.clear();
    river(&p, &mut host, "Creek INFO");
    assert!(host.infos.iter().any(|i| i.contains("Culvert 'C1' at 0+060.00") && i.contains("D=1000")), "{:?}", host.infos);
    host.infos.clear();
    run(&p, &mut host, "Creek");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|i| i.contains("Culvert 'C1' Q 10.000")), "{:?}", host.infos);
    let r = river::load_results(&p.dir, "Creek").unwrap();
    let pf = &r.profiles[0];
    assert!(pf.error.is_none(), "{:?}", pf.error);
    assert_eq!(pf.structures.len(), 2);
    for s in &pf.structures {
        assert!((s.q_structure + s.q_road - 10.0).abs() < 1e-9);
        assert!(s.ws_up > s.tw, "{s:?}");
    }
    for ext in ["csv", "html"] {
        assert!(p.dir.join("reports").join(format!("Creek_RiverStructures.{ext}")).is_file());
    }
    let mut h = TestHost::new();
    with_config(&p, || super::super::rpt(&mut h, "RD_RPTRIVERSTRUCT", "Creek OUT=csv"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let rows = civil_engine::report_creator::sources::river_structure_rows(&civil_engine::report_creator::sources::river_runs(&p.core()));
    assert_eq!(rows.rows.len(), 2);
    river(&p, &mut host, "Creek WEIR DELETE NAME=Weir_1");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("Weir 'Weir 1' deleted") && host.infos.last().unwrap().contains("out of date"), "{:?}", host.infos.last());
    assert_eq!(river::load_river(&p.dir, "Creek").unwrap().1.structures.len(), 1);
}
