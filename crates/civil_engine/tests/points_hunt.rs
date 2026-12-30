// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 10 (#1835): COGO points at the engine level. The operations
//! behind RD_POINT*: edit, move, delete, renumber, lock, groups, description
//! keys and CSV import/export, through a save and load.

use civil_engine::points::{
    format_points, full_description, match_key, parse_points, parse_range, shown_description, CogoPoint, DescKey, PointEdit, PointFormat, PointGroup, PointStore, Rule,
    Transform,
};

fn point(number: u32, northing: f64, easting: f64, elevation: Option<f64>, desc: &str) -> CogoPoint {
    CogoPoint { number, name: None, northing, easting, elevation, desc: desc.into(), layer: None }
}

fn store_of(points: Vec<CogoPoint>) -> PointStore {
    let mut s = PointStore { points, ..Default::default() };
    s.ensure_all_points();
    s
}

fn numbers(store: &PointStore) -> Vec<u32> {
    store.points.iter().map(|p| p.number).collect()
}

/// Every coordinate stored is finite: a point file with NaN must not put
/// NaN into the project.
fn assert_finite(store: &PointStore) {
    for p in &store.points {
        assert!(p.northing.is_finite() && p.easting.is_finite() && p.elevation.is_none_or(f64::is_finite), "point {} is not finite: {p:?}", p.number);
    }
}

#[test]
fn csv_export_then_import_gives_the_same_points() {
    let pts = vec![
        point(1, 1234.56789, 9876.54321, Some(101.23456789), "TOP BANK, LEFT"),
        point(2, -0.00004, 5_000_000.123456, None, "He said \"hi\""),
        point(3, 1_000_000.123456789, 2_000_000.987654321, Some(-3.5), "CL & <x>"),
    ];
    let f = PointFormat::parse("PNEZD").unwrap();
    let text = format_points(&pts, &f);
    let (back, warnings) = parse_points(&text, &f).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(warnings.is_empty(), "{warnings:?}\n{text}");
    assert_eq!(back.len(), pts.len(), "{text}");
    for (a, b) in pts.iter().zip(&back) {
        assert_eq!((a.number, a.desc.as_str()), (b.number, b.desc.as_str()), "point {}\n{text}", a.number);
        assert!((a.northing - b.northing).abs() <= 1e-6, "point {} northing {} -> {}\n{text}", a.number, a.northing, b.northing);
        assert!((a.easting - b.easting).abs() <= 1e-6, "point {} easting {} -> {}\n{text}", a.number, a.easting, b.easting);
        match (a.elevation, b.elevation) {
            (Some(x), Some(y)) => assert!((x - y).abs() <= 1e-6, "point {} elevation {x} -> {y}\n{text}", a.number),
            (x, y) => assert_eq!(x.is_some(), y.is_some(), "point {} elevation {x:?} -> {y:?}", a.number),
        }
    }
}

#[test]
fn csv_column_orders_and_named_points() {
    let pts = vec![point(7, 10.123456, 20.654321, Some(3.25), "EP")];
    for format in ["PNEZD", "PENZD", "NEZ", "ENZ", "PZEND"] {
        let f = PointFormat::parse(format).unwrap();
        let text = format_points(&pts, &f);
        let (back, warnings) = parse_points(&text, &f).unwrap_or_else(|e| panic!("{format}: {e}\n{text}"));
        assert!(warnings.is_empty(), "{format}: {warnings:?}");
        assert_eq!(back.len(), 1, "{format}: {text}");
        let b = &back[0];
        assert!((b.northing - pts[0].northing).abs() <= 1e-6 && (b.easting - pts[0].easting).abs() <= 1e-6, "{format}: {text}");
        if format.contains('P') {
            assert_eq!(b.number, 7, "{format}: {text}");
        }
    }
    // A description holding a comma or a quote, in a column before the
    // last: its quotes must protect the separators inside it.
    for desc in ["TOP, BANK", "He said \"hi\"", "TREE 12\""] {
        let pts = vec![point(7, 10.123456, 20.654321, Some(3.25), desc)];
        let f = PointFormat::parse("PDNEZ").unwrap();
        let text = format_points(&pts, &f);
        let (back, warnings) = parse_points(&text, &f).unwrap_or_else(|e| panic!("{desc}: {e}\n{text}"));
        assert!(warnings.is_empty(), "{desc}: {warnings:?}\n{text}");
        assert_eq!(back[0].desc, desc, "{text}");
        assert!((back[0].northing - 10.123456).abs() <= 1e-6 && (back[0].easting - 20.654321).abs() <= 1e-6, "{desc}: {text}");
        assert_eq!(back[0].elevation, Some(3.25), "{desc}: {text}");
    }
    // An inch mark inside an unquoted field is literal: it must not open a
    // quoted field and swallow the coordinates after it.
    let f = PointFormat::parse("PDNEZ").unwrap();
    let (pts, warnings) = parse_points("1,TREE 12\",100,200,10\n", &f).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = &pts[0];
    assert_eq!((p.number, p.desc.as_str(), p.northing, p.easting, p.elevation), (1, "TREE 12\"", 100.0, 200.0, Some(10.0)));
    // A point file's name (a non-numeric P) keeps the name and gets number 0.
    // The CSV export writes the number, so a named point loses the name;
    // see docs/points-hunt.md.
    let f = PointFormat::parse("PNEZD").unwrap();
    let (pts, _) = parse_points("STA 1,10,20,30,EP\n", &f).unwrap();
    assert_eq!((pts[0].number, pts[0].name.as_deref()), (0, Some("STA 1")));
    assert!(format_points(&pts, &f).starts_with("0,"), "{}", format_points(&pts, &f));
}

#[test]
fn store_survives_a_save_and_load() {
    let mut store = store_of(vec![
        point(1, 1.0, 2.0, Some(3.0), "EP"),
        point(2, 4.0, 5.0, None, "CL"),
        point(3, 6.0, 7.0, Some(8.0), "DITCH"),
    ]);
    store.push_group(PointGroup { name: "Topo".into(), points: vec![1, 3], ..Default::default() });
    store.set_locked(&[2], true);
    store.next_number = Some(100);
    let text = serde_json::to_string_pretty(&store).unwrap();
    let back: PointStore = serde_json::from_str(&text).unwrap();
    assert_eq!(back, store);
    // An older file without the newer fields loads with their defaults.
    let old = r#"{"points":[{"number":1,"northing":2.0,"easting":3.0,"desc":"EP"}]}"#;
    let s: PointStore = serde_json::from_str(old).unwrap();
    assert_eq!((s.points.len(), s.groups.len(), s.locked.len(), s.next_number), (1, 0, 0, None));
}

#[test]
fn locked_points_never_change() {
    let mut store = store_of(vec![
        point(1, 0.0, 0.0, Some(10.0), "A"),
        point(2, 10.0, 0.0, Some(20.0), "B"),
        point(3, 20.0, 0.0, Some(30.0), "C"),
    ]);
    store.push_group(PointGroup { name: "All".into(), points: vec![1, 2, 3], ..Default::default() });
    store.set_locked(&[2], true);
    let locked_before = store.get(2).cloned().unwrap();

    // Move, rotate and scale skip it; edit and DZ skip it.
    assert_eq!(store.transform(&[1, 2, 3], Transform::Move { dn: 5.0, de: 5.0, dz: 5.0 }), 2);
    assert_eq!(store.get(2), Some(&locked_before));
    assert_eq!(store.edit(&[1, 2], &PointEdit { northing: None, easting: None, elevation: Some(None), desc: None, dz: None }).unwrap(), 0);
    assert_eq!(store.get(2), Some(&locked_before));
    assert_eq!(store.edit(&[2], &PointEdit { northing: Some(99.0), ..Default::default() }).unwrap(), 0);
    assert_eq!(store.get(2), Some(&locked_before));

    // Delete keeps it and its group membership; renumber leaves it and its
    // number; a collision with it is refused and named as locked.
    let gone = store.delete(&[1, 2]);
    assert_eq!(gone.iter().map(|p| p.number).collect::<Vec<_>>(), vec![1]);
    assert_eq!(store.get(2), Some(&locked_before));
    assert_eq!(store.members("All").unwrap(), vec![2, 3]);
    let err = store.renumber(&[3], -1).unwrap_err().to_string();
    assert!(err.contains("3 → 2") && err.contains("(locked)"), "{err}");
    assert_eq!(numbers(&store), vec![2, 3]);
    assert_eq!(store.renumber(&[3], 7).unwrap(), 1);
    assert_eq!(numbers(&store), vec![2, 10]);
    assert_eq!(store.members("All").unwrap(), vec![2, 10]);
    // There is no way to change a locked point's number.
    assert_eq!(store.renumber(&[2], 100).unwrap(), 0);
    assert_eq!(numbers(&store), vec![2, 10]);
    assert_eq!(store.get(2), Some(&locked_before));
}

#[test]
fn renumber_collisions_are_refused() {
    let mut store = store_of(vec![point(1, 0.0, 0.0, None, "A"), point(2, 0.0, 0.0, None, "B")]);
    // 1 and 2 may move together into 2 and 3: 2 is moving, so no clash.
    assert_eq!(store.renumber(&[1, 2], 1).unwrap(), 2);
    assert_eq!(numbers(&store), vec![2, 3]);
    // The message names a clash with a point outside the range.
    let mut store = store_of(vec![point(1, 0.0, 0.0, None, "A"), point(2, 0.0, 0.0, None, "B")]);
    let e = store.renumber(&[1], 1).unwrap_err().to_string();
    assert!(e.contains("1 → 2"), "{e}");
    // A locked target is named as locked.
    store.set_locked(&[2], true);
    let e = store.renumber(&[1], 1).unwrap_err().to_string();
    assert!(e.contains("1 → 2") && e.contains("locked"), "{e}");
    // Below 1 is refused; unknown numbers are refused.
    let e = store.renumber(&[1], -1).unwrap_err().to_string();
    assert!(e.contains("not a valid point number"), "{e}");
    let e = store.renumber(&[9], 1).unwrap_err().to_string();
    assert!(e.contains("No points numbered 9"), "{e}");
    // Nothing changed by any refusal.
    assert_eq!(numbers(&store), vec![1, 2]);
}

#[test]
fn groups_follow_add_delete_and_renumber() {
    let mut store = PointStore::default();
    let (numbers, renumbered) = store.add(vec![point(1, 0.0, 0.0, None, "EP 1"), point(1, 0.0, 0.0, None, "EP 2"), point(0, 0.0, 0.0, None, "CL")], Some("Topo"));
    assert_eq!(renumbered, 1, "the repeated 1 is renumbered; the unnamed one is just numbered");
    assert_eq!(numbers.len(), 3);
    assert_eq!(store.members("Topo").unwrap(), numbers);
    // A rule group: numbers, descriptions, elevations, other groups.
    store.push_group(PointGroup { name: "EP".into(), include: Rule { desc: vec!["EP*".into()], ..Default::default() }, ..Default::default() });
    let ep = store.members("EP").unwrap();
    assert_eq!(ep.len(), 2);
    store.push_group(PointGroup { name: "High".into(), include: Rule { elev: Some((Some(5.0), None)), ..Default::default() }, ..Default::default() });
    assert!(store.members("High").unwrap().is_empty(), "no elevations here");
    // A group referring to a group; a loop is refused.
    store.push_group(PointGroup { name: "Both".into(), include: Rule { groups: vec!["Topo".into(), "EP".into()], ..Default::default() }, ..Default::default() });
    assert_eq!(store.members("Both").unwrap(), numbers);
    store.push_group(PointGroup { name: "Loop A".into(), include: Rule { groups: vec!["Loop B".into()], ..Default::default() }, ..Default::default() });
    store.push_group(PointGroup { name: "Loop B".into(), include: Rule { groups: vec!["Loop A".into()], ..Default::default() }, ..Default::default() });
    let e = store.members("Loop A").unwrap_err().to_string();
    assert!(e.contains("loop"), "{e}");
    assert!(store.check_groups().is_err());
    // Delete removes the point from fixed and rule memberships.
    store.delete(&[numbers[0]]);
    assert!(!store.members("Topo").unwrap().contains(&numbers[0]));
    assert!(!store.members("EP").unwrap().contains(&numbers[0]));
    // The built-in All Points is last and holds everyone.
    let all = store.groups.last().unwrap();
    assert!(all.is_all_points());
    assert_eq!(store.members("All Points").unwrap(), numbers[1..].to_vec());
}

#[test]
fn description_keys_match_and_apply() {
    let keys = vec![
        DescKey { code: "EP*".into(), full: Some("Edge $0 at $1".into()), group: Some("EP".into()), layer: Some("C-TOPO".into()), ..Default::default() },
        DescKey { code: "TREE".into(), full: Some("Tree $*".into()), group: Some("Trees".into()), ..Default::default() },
    ];
    assert!(match_key(&keys, "EP 12").is_some_and(|k| k.code == "EP*"));
    assert!(match_key(&keys, "ep-right").is_some_and(|k| k.code == "EP*"), "any case");
    assert!(match_key(&keys, "TREE OAK").is_some_and(|k| k.code == "TREE"));
    assert!(match_key(&keys, "CL").is_none(), "the first word only");
    assert_eq!(full_description("Edge $0 at $1", "EP 12"), "Edge EP at 12");
    assert_eq!(full_description("Raw: $*", "EP 12 left"), "Raw: EP 12 left");
    assert_eq!(full_description("$2/$9", "EP 12"), "/");
    assert_eq!(shown_description(&keys, "EP 12"), "Edge EP at 12");
    assert_eq!(shown_description(&keys, "TREE OAK"), "Tree TREE OAK");
    assert_eq!(shown_description(&keys, "CL 1"), "CL 1");

    let mut store = store_of(vec![point(1, 0.0, 0.0, None, "EP 12"), point(2, 0.0, 0.0, None, "CL"), point(3, 0.0, 0.0, None, "TREE OAK")]);
    let added = store.assign_key_groups(&keys, &[1, 2, 3]);
    let mut added = added;
    added.sort();
    assert_eq!(added, vec![("EP".to_string(), 1), ("Trees".to_string(), 1)]);
    assert_eq!(store.members("EP").unwrap(), vec![1]);
    assert_eq!(store.members("Trees").unwrap(), vec![3]);
    // Applying again adds nothing new.
    assert!(store.assign_key_groups(&keys, &[1, 3]).is_empty());
}

#[test]
fn bad_csv_rows_are_named_and_never_nan() {
    let f = PointFormat::parse("PNEZD").unwrap();
    // Line 3 has no coordinates; line 4 has a bad elevation; line 5 is NaN.
    let text = "1,10,20,30,EP\n2,11,21,31,CL\n3,x,22,32,CL\n4,12,23,zz,TOP\n5,NaN,24,34,CL\n6,13,inf,35,CL\n";
    let (pts, warnings) = parse_points(text, &f).unwrap();
    assert_eq!(pts.len(), 3, "{pts:?}");
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(warnings[0].contains("Line 3") && warnings[0].contains("no coordinates"), "{warnings:?}");
    assert!(warnings[1].contains("Line 4") && warnings[1].contains("elevation 'zz'"), "{warnings:?}");
    assert!(warnings[2].contains("Line 5"), "{warnings:?}");
    assert_finite(&PointStore { points: pts, ..Default::default() });
    // Only the first non-blank row may be a header, and it is named too;
    // every later bad row is reported, even before the first good point.
    let (pts, warnings) = parse_points("1,x,0,0,EP\n2,1,2,3,CL\n", &f).unwrap();
    assert_eq!(pts.len(), 1);
    assert_eq!(warnings, ["Line 1: no coordinates, taken as a header"]);
    let (pts, warnings) = parse_points("P,N,E,Z,D\n# comment\n\n1,x,0,0,EP\n2,x,0,0,EP\n3,1,2,3,CL\n", &f).unwrap();
    assert_eq!(pts.len(), 1);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(warnings[0], "Line 1: no coordinates, taken as a header");
    assert!(warnings[1].starts_with("Line 4: no coordinates, skipped"), "{warnings:?}");
    assert!(warnings[2].starts_with("Line 5: no coordinates, skipped"), "{warnings:?}");
    // Nothing at all is a clear refusal.
    for text in ["", "# only a comment\n", "a header with no points\n"] {
        let e = parse_points(text, &f).unwrap_err().to_string();
        assert!(e.contains("No points found"), "{text:?}: {e}");
    }
    // Huge but finite coordinates are read (no panic).
    let (pts, _) = parse_points("1,1e300,1e300,1e300,EP\n", &f).unwrap();
    assert!(pts[0].northing.is_finite() && pts[0].elevation.is_some_and(f64::is_finite));
}

#[test]
fn point_ranges_and_formats_refuse_bad_input() {
    assert_eq!(parse_range("10-12,15,12").unwrap(), vec![10, 11, 12, 15]);
    assert_eq!(parse_range("7").unwrap(), vec![7]);
    for (text, needle) in [("0", "not a point number"), ("abc", "not a point number"), ("12-10", "backwards"), ("", "No point numbers")] {
        let e = parse_range(text).unwrap_err().to_string();
        assert!(e.contains(needle), "{text:?}: {e}");
    }
    let e = parse_range("1-2000000").unwrap_err().to_string();
    assert!(e.contains("too long"), "{e}");
    for (fmt, needle) in [("PZD", "needs N and E"), ("PNNE", "repeats 'N'"), ("PNQ", "is not one of"), ("", "needs N and E")] {
        let e = PointFormat::parse(fmt).unwrap_err().to_string();
        assert!(e.contains(needle), "{fmt:?}: {e}");
    }
}

/// The user's real Cad_Test points (a copy of `points.json`, never the
/// original): every row exports and imports back within 1e-6.
#[test]
fn real_cad_test_points_round_trip_as_csv() {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let source = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| home.join("CivilProjects/Cad_Test"));
    if !source.join("points.json").is_file() {
        eprintln!("skipping: no Cad_Test points at {}", source.display());
        return;
    }
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("points-hunt-real");
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("points.json");
    std::fs::copy(source.join("points.json"), &copy).unwrap();
    let store: PointStore = serde_json::from_str(&std::fs::read_to_string(&copy).unwrap()).unwrap();
    assert!(store.points.len() > 1000, "{} point(s)", store.points.len());
    assert_finite(&store);
    let f = PointFormat::parse("PNEZD").unwrap();
    let text = format_points(&store.points, &f);
    assert_eq!(text.lines().count(), store.points.len(), "every point is written");
    let (back, warnings) = parse_points(&text, &f).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(back.len(), store.points.len());
    for (a, b) in store.points.iter().zip(&back) {
        assert_eq!((a.number, a.desc.as_str()), (b.number, b.desc.as_str()), "point {}", a.number);
        assert!((a.northing - b.northing).abs() <= 1e-6 && (a.easting - b.easting).abs() <= 1e-6, "point {}: {a:?} -> {b:?}", a.number);
        match (a.elevation, b.elevation) {
            (Some(x), Some(y)) => assert!((x - y).abs() <= 1e-6, "point {}: {x} -> {y}", a.number),
            (x, y) => assert_eq!(x.is_some(), y.is_some(), "point {}", a.number),
        }
    }
}
