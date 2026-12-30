// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::points::{parse_points, preview_rows, CogoPoint, PointFormat, PointStore};

fn pnezd() -> PointFormat {
    PointFormat::parse("PNEZD").unwrap()
}

#[test]
fn reads_civil3d_point_files() {
    let text = "\u{feff}Point,Northing,Easting,Elevation,Description\n\
                1,5000.0,2000.0,101.25,EP\n\
                2,5010.5,2003.25,101.5,TOP BANK, LEFT\n\
                # a comment\n\n\
                CP7,5020,2010,,\n";
    let (pts, warn) = parse_points(text, &pnezd()).unwrap();
    assert_eq!(warn, ["Line 1: no coordinates, taken as a header"]);
    assert_eq!(pts.len(), 3);
    assert_eq!(pts[0], CogoPoint { number: 1, name: None, northing: 5000.0, easting: 2000.0, elevation: Some(101.25), desc: "EP".into(), layer: None });
    assert_eq!(pts[1].desc, "TOP BANK, LEFT");
    assert_eq!((pts[2].number, pts[2].name.as_deref(), pts[2].elevation), (0, Some("CP7"), None));

    // Space separated PENZD, with runs of spaces.
    let (pts, _) = parse_points("10   2000  5000   99.5  TREE OAK\n11 2001 5001 99.6\n", &PointFormat::parse("PENZD").unwrap()).unwrap();
    assert_eq!((pts[0].number, pts[0].northing, pts[0].easting, pts[0].desc.as_str()), (10, 5000.0, 2000.0, "TREE OAK"));
    assert_eq!(pts[1].desc, "");
    // Tabs, NEZ.
    let (pts, _) = parse_points("1.5\t2.5\t3.5\n", &PointFormat::parse("NEZ").unwrap()).unwrap();
    assert_eq!((pts[0].number, pts[0].northing, pts[0].easting, pts[0].elevation), (0, 1.5, 2.5, Some(3.5)));
    // Bad lines after the first point are reported.
    let (pts, warn) = parse_points("1,0,0,0\n2,x,0,0\n", &pnezd()).unwrap();
    assert_eq!((pts.len(), warn.len()), (1, 1));
    assert!(parse_points("nothing here\n", &pnezd()).is_err());
    assert!(PointFormat::parse("PZD").is_err() && PointFormat::parse("PNNE").is_err() && PointFormat::parse("PNEQ").is_err());
}

#[test]
fn reads_point_files_from_windows_excel() {
    let unix = "1,5000.0,2000.0,101.25,EP\n2,5010.5,2003.25,101.5,TOP BANK; LEFT; OLD; X\n";
    let (want, _) = parse_points(unix, &pnezd()).unwrap();
    assert_eq!(want[1].desc, "TOP BANK; LEFT; OLD; X", "a comma file keeps semicolons in its description");
    // CRLF line ends and a byte order mark.
    let crlf = format!("\u{feff}{}", unix.replace('\n', "\r\n"));
    assert_eq!(parse_points(&crlf, &pnezd()).unwrap().0, want);
    // A decimal-comma locale: semicolons between fields, commas in numbers.
    let semi = "1;5000,0;2000,0;101,25;EP\r\n2;5010,5;2003,25;101,5;TOP BANK; LEFT; OLD; X\r\n";
    assert_eq!(parse_points(semi, &pnezd()).unwrap().0, want);
    // Tabs with decimal commas, no elevation.
    let (pts, _) = parse_points("7\t5000,5\t2000,25\t\tCP\r\n", &pnezd()).unwrap();
    assert_eq!((pts[0].northing, pts[0].easting, pts[0].elevation, pts[0].desc.as_str()), (5000.5, 2000.25, None, "CP"));
}

#[test]
fn preview_rows_split_by_format() {
    let text = "\u{feff}Point,Northing,Easting,Elevation,Description\n\
                1,5000,2000,101.25,EP\n\
                # comment\n\n\
                2,5010,2003,,\n\
                3,5020,2010,99,TOP BANK, LEFT\n";
    // A header row stays (it is in the file); comments and blanks go.
    let (headers, rows) = preview_rows(text, &pnezd(), 8);
    assert_eq!(headers, ["P", "N", "E", "Z", "D"]);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0], ["Point", "Northing", "Easting", "Elevation", "Description"]);
    assert_eq!(rows[1], ["1", "5000", "2000", "101.25", "EP"]);
    assert_eq!(rows[3], ["3", "5020", "2010", "99", "TOP BANK, LEFT"], "the description takes the rest");
    // The same rows in another column order.
    let (headers, rows) = preview_rows(text, &PointFormat::parse("PENZD").unwrap(), 8);
    assert_eq!(headers, ["P", "E", "N", "Z", "D"]);
    assert_eq!(rows[1], ["1", "5000", "2000", "101.25", "EP"]);
    // At most `max_rows`.
    let (_, rows) = preview_rows(text, &pnezd(), 2);
    assert_eq!(rows.len(), 2);
}

#[test]
fn point_layer_round_trips_and_old_files_load_without_one() {
    let (mut pts, _) = parse_points("1,0,0,1,EP\n", &pnezd()).unwrap();
    pts[0].layer = Some("C-IMPORT".into());
    let store = PointStore { points: pts, groups: vec![], ..Default::default() };
    let j = serde_json::to_string(&store).unwrap();
    assert!(j.contains("\"layer\":\"C-IMPORT\""), "{j}");
    assert_eq!(serde_json::from_str::<PointStore>(&j).unwrap(), store);
    let old: PointStore = serde_json::from_str(r#"{"points":[{"number":1,"northing":0.0,"easting":0.0,"desc":"EP"}]}"#).unwrap();
    assert_eq!(old.points[0].layer, None);
}

#[test]
fn duplicate_numbers_are_renumbered_and_grouped() {
    let mut store = PointStore::default();
    let (pts, _) = parse_points("1,0,0,1\n2,1,1,2\n,2,2,3\n", &pnezd()).unwrap();
    let (nums, renumbered) = store.add(pts, Some("Survey"));
    assert_eq!((nums, renumbered), (vec![1, 2, 3], 0));
    let (pts, _) = parse_points("2,5,5,5\n9,6,6,6\n", &pnezd()).unwrap();
    let (nums, renumbered) = store.add(pts, Some("survey"));
    assert_eq!((nums, renumbered), (vec![4, 9], 1));
    // The import made the built-in All Points group too.
    assert_eq!(store.groups.len(), 2);
    assert!(store.groups.last().unwrap().is_all_points());
    assert_eq!(store.select(Some("SURVEY")).unwrap().len(), 5);
    assert_eq!(store.select(None).unwrap().len(), 5);
    assert!(store.select(Some("nope")).is_err());
    let j = serde_json::to_string(&store).unwrap();
    assert_eq!(serde_json::from_str::<PointStore>(&j).unwrap(), store);
}

#[test]
fn format_round_trips() {
    use civil_engine::points::{format_points, parse_points, PointFormat};
    let f = PointFormat::parse("PNEZD").unwrap();
    let (pts, _) = parse_points("1,5000.1234,2000.5,101.25,EP\n2,5001,2001,,\n3,5002,2002,99,TREE OAK\n", &f).unwrap();
    let text = format_points(&pts, &f);
    assert_eq!(text, "1,5000.123400,2000.500000,101.250000,EP\n2,5001.000000,2001.000000,,\n3,5002.000000,2002.000000,99.000000,TREE OAK\n");
    let (back, w) = parse_points(&text, &f).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(back, pts);
    let enz = format_points(&pts[..1], &PointFormat::parse("PENZ").unwrap());
    assert_eq!(enz, "1,2000.500000,5000.123400,101.250000\n");
}

// --- Create, edit, delete and renumber (Civil 3D Create Points, Point Editor, Renumber) ---

use civil_engine::points::{describe_numbers, parse_range, PointEdit};

fn store(numbers: &[u32]) -> PointStore {
    let mut s = PointStore::default();
    let pts = numbers.iter().map(|&n| CogoPoint { number: n, name: None, northing: n as f64, easting: 2.0 * n as f64, elevation: Some(100.0 + n as f64), desc: "P".into(), layer: None }).collect();
    s.add(pts, Some("ALL"));
    s
}

#[test]
fn ranges() {
    assert_eq!(parse_range("12").unwrap(), [12]);
    assert_eq!(parse_range("10-13").unwrap(), [10, 11, 12, 13]);
    assert_eq!(parse_range("15-17, 10,12 ,16").unwrap(), [10, 12, 15, 16, 17]);
    for bad in ["", "0", "5-3", "a", "1-x", "-3", "1-2000000"] {
        assert!(parse_range(bad).is_err(), "{bad}");
    }
    assert_eq!(describe_numbers(&[1, 2, 3, 7, 9, 10]), "1-3,7,9-10");
}

#[test]
fn next_free_numbers() {
    let s = store(&[1, 2, 3, 10, 12]);
    assert_eq!(s.free_numbers(None, 3), [13, 14, 15], "after the highest");
    assert_eq!(s.free_numbers(Some(2), 4), [4, 5, 6, 7], "from N, past used ones");
    assert_eq!(s.free_numbers(Some(9), 3), [9, 11, 13]);
    assert_eq!(PointStore::default().free_numbers(None, 2), [1, 2]);
}

#[test]
fn edit_points() {
    let mut s = store(&[1, 2, 3]);
    // DZ on a range; a point without elevation is left so.
    s.points[1].elevation = None;
    let n = s.edit(&[1, 2, 3], &PointEdit { dz: Some(-0.5), ..Default::default() }).unwrap();
    assert_eq!(n, 2);
    assert_eq!(s.get(1).unwrap().elevation, Some(100.5));
    assert_eq!(s.get(2).unwrap().elevation, None);
    // Move one point, clear its elevation, new description.
    s.edit(&[3], &PointEdit { northing: Some(50.0), easting: Some(60.0), elevation: Some(None), desc: Some("EP".into()), dz: None }).unwrap();
    let p = s.get(3).unwrap();
    assert_eq!((p.northing, p.easting, p.elevation, p.desc.as_str()), (50.0, 60.0, None, "EP"));
    // Refusals.
    assert!(s.edit(&[1, 2], &PointEdit { northing: Some(1.0), ..Default::default() }).is_err());
    assert!(s.edit(&[1], &PointEdit { elevation: Some(Some(1.0)), dz: Some(1.0), ..Default::default() }).is_err());
    assert!(s.edit(&[1, 9], &PointEdit { dz: Some(1.0), ..Default::default() }).unwrap_err().to_string().contains('9'));
    assert_eq!(s.get(1).unwrap().elevation, Some(100.5), "a refused edit changes nothing");
}

#[test]
fn delete_points_and_groups() {
    let mut s = store(&[1, 2, 3, 4]);
    s.groups.push(civil_engine::points::PointGroup { name: "B".into(), points: vec![2, 4], ..Default::default() });
    let gone = s.delete(&[2, 3, 99]);
    assert_eq!(gone.iter().map(|p| p.number).collect::<Vec<_>>(), [2, 3]);
    assert_eq!(s.points.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 4]);
    assert_eq!(s.group("ALL").unwrap().points, [1, 4]);
    assert_eq!(s.group("B").unwrap().points, [4]);
    assert_eq!(s.existing(&[1, 2, 4]).unwrap(), [1, 4]);
    assert!(s.existing(&[2, 3]).is_err());
}

#[test]
fn renumber_points() {
    let mut s = store(&[1, 2, 3, 10, 11]);
    // 1-3 + 9 → 10-12 clashes with 10 and 11, which aren't moving.
    let e = s.renumber(&[1, 2, 3], 9).unwrap_err().to_string();
    assert!(e.contains("1 → 10") && e.contains("2 → 11") && !e.contains("3 →"), "{e}");
    // A range moving onto itself is fine: 10-11 + 1 → 11-12.
    assert_eq!(s.renumber(&[10, 11], 1).unwrap(), 2);
    assert_eq!(s.points.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3, 11, 12]);
    // Coordinates go with the point; groups follow.
    assert_eq!(s.get(12).unwrap().northing, 11.0);
    assert_eq!(s.group("ALL").unwrap().points, [1, 2, 3, 11, 12]);
    // Below 1 is refused; a range that's partly empty renumbers what exists.
    assert!(s.renumber(&[1], -1).is_err());
    assert_eq!(s.renumber(&[1, 2, 3, 4, 5], 100).unwrap(), 3);
    assert_eq!(s.points.iter().map(|p| p.number).collect::<Vec<_>>(), [11, 12, 101, 102, 103]);
}

// --- Point groups by rule (Civil 3D Point Group Properties) ---

use civil_engine::points::{wildcard, PointGroup, Rule};

fn pt(n: u32, z: Option<f64>, desc: &str) -> CogoPoint {
    CogoPoint { number: n, name: None, northing: n as f64, easting: 0.0, elevation: z, desc: desc.into(), layer: None }
}

fn ruled() -> PointStore {
    let mut s = PointStore::default();
    s.add(vec![pt(1, Some(100.0), "EP 1"), pt(2, Some(105.0), "ep-left"), pt(3, None, "EPX"), pt(4, Some(110.0), "CL"), pt(5, Some(95.0), "TREE oak")], None);
    s
}

fn group(name: &str, fixed: &[u32], include: Rule, exclude: Rule) -> PointGroup {
    PointGroup { name: name.into(), points: fixed.to_vec(), include, exclude, style: None }
}

#[test]
fn wildcards() {
    assert!(wildcard("EP*", "ep-left") && wildcard("EP*", "EP") && wildcard("ep*", "EP 1"));
    assert!(!wildcard("EP*", "XEP"));
    assert!(wildcard("?L", "CL") && !wildcard("?L", "CLX") && !wildcard("?L", "L"));
    assert!(wildcard("*oak", "TREE oak") && wildcard("T*E*k", "TREE oak") && wildcard("*", ""));
    assert!(!wildcard("", "x") && wildcard("", ""));
    assert!(wildcard("a*b*c", "aXXbYYc") && !wildcard("a*b*c", "aXXbYY"));
}

#[test]
fn group_rules() {
    let mut s = ruled();
    let r = |f: fn(&mut Rule)| {
        let mut r = Rule::default();
        f(&mut r);
        r
    };
    s.groups = vec![
        group("EP", &[], r(|r| r.desc = vec!["EP*".into()]), Rule::default()),
        // Elevations 100 and up (open top): point 3 (no z) never matches.
        group("HIGH", &[], r(|r| r.elev = Some((Some(100.0), None))), Rule::default()),
        group("LOW", &[], r(|r| r.elev = Some((None, Some(100.0)))), Rule::default()),
        // Fixed 4 plus EP*, less what's in LOW (1 and 5).
        group("MIX", &[4], r(|r| r.groups = vec!["EP".into()]), r(|r| r.groups = vec!["low".into()])),
        group("ALLBUT", &[], r(|r| r.all = true), r(|r| r.numbers = Some("2-3".into()))),
        group("FIXED", &[5, 99], Rule::default(), Rule::default()),
    ];
    assert_eq!(s.members("EP").unwrap(), [1, 2, 3]);
    assert_eq!(s.members("HIGH").unwrap(), [1, 2, 4]);
    assert_eq!(s.members("LOW").unwrap(), [1, 5]);
    assert_eq!(s.members("MIX").unwrap(), [2, 3, 4]);
    assert_eq!(s.members("ALLBUT").unwrap(), [1, 4, 5]);
    assert_eq!(s.members("FIXED").unwrap(), [5], "fixed numbers without a point are left out");
    assert_eq!(s.select(Some("ep")).unwrap().len(), 3);
    s.check_groups().unwrap();
    // Dynamic: a new matching point joins without touching the group.
    s.add(vec![pt(0, Some(120.0), "EP new")], None);
    assert_eq!(s.members("EP").unwrap(), [1, 2, 3, 6]);
    assert_eq!(s.members("HIGH").unwrap(), [1, 2, 4, 6]);
    // A changed elevation moves a point between groups.
    s.edit(&[5], &civil_engine::points::PointEdit { elevation: Some(Some(101.0)), ..Default::default() }).unwrap();
    assert!(s.members("HIGH").unwrap().contains(&5) && !s.members("LOW").unwrap().contains(&5));
    // Loops are refused, and an unknown group is an error.
    s.groups.push(group("A", &[], r(|r| r.groups = vec!["B".into()]), Rule::default()));
    s.groups.push(group("B", &[], Rule::default(), r(|r| r.groups = vec!["a".into()])));
    let e = s.members("A").unwrap_err().to_string();
    assert!(e.contains("loop") && e.contains("A → B → A"), "{e}");
    assert!(s.check_groups().is_err());
    s.groups.retain(|g| g.name != "A" && g.name != "B");
    s.groups.push(group("SELF", &[], r(|r| r.groups = vec!["SELF".into()]), Rule::default()));
    assert!(s.members("SELF").is_err());
    s.groups.pop();
    s.groups.push(group("BAD", &[], r(|r| r.groups = vec!["nope".into()]), Rule::default()));
    assert!(s.members("BAD").unwrap_err().to_string().contains("nope"));
}

#[test]
fn stored_group_names_ignore_only_case() {
    let mut s = ruled();
    // A new name is the same group only in the same spelling: A_B beside A B.
    s.add(vec![pt(10, Some(1.0), "X")], Some("A B"));
    s.add(vec![pt(11, Some(1.0), "Y")], Some("A_B"));
    assert_eq!(s.group("A B").unwrap().points, [10]);
    assert_eq!(s.group("A_B").unwrap().points, [11]);
    // Any case of the same spelling is the same group.
    s.add(vec![pt(12, Some(1.0), "Z")], Some("a b"));
    assert_eq!(s.group("A B").unwrap().points, [10, 12]);
    // A rule refers to a group as stored: with 'Old Ground' gone, a later
    // 'Old_Ground' is not silently used instead.
    s.groups.push(group("Ref", &[], Rule { groups: vec!["Old Ground".into()], ..Default::default() }, Rule::default()));
    s.groups.push(group("Old_Ground", &[], Rule { desc: vec!["EP*".into()], ..Default::default() }, Rule::default()));
    let e = s.members("Ref").unwrap_err().to_string();
    assert!(e.contains("Old Ground"), "{e}");
    s.groups.push(group("Old Ground", &[], Rule { desc: vec!["CL".into()], ..Default::default() }, Rule::default()));
    assert_eq!(s.members("Ref").unwrap(), [4]);
}

#[test]
fn old_group_json_loads() {
    let old = r#"{"points":[{"number":1,"northing":0.0,"easting":0.0}],"groups":[{"name":"G","points":[1]}]}"#;
    let s: PointStore = serde_json::from_str(old).unwrap();
    assert_eq!(s.members("G").unwrap(), [1]);
    assert_eq!(serde_json::to_string(&s).unwrap(), old, "saved unchanged");
    // A ruled group round-trips.
    let mut s = ruled();
    s.groups.push(group("R", &[], Rule { desc: vec!["EP*".into()], elev: Some((None, Some(3.0))), ..Default::default() }, Rule { numbers: Some("1".into()), ..Default::default() }));
    let back: PointStore = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

#[test]
fn surfaces_to_rebuild() {
    use civil_engine::surface::{surfaces_using, Definition, SurfaceData, Tin};
    let surf = |name: &str, groups: &[&str]| SurfaceData {
        name: name.into(),
        desc: None,
        definition: Definition::Points { groups: groups.iter().map(|g| g.to_string()).collect(), breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 },
        style: Default::default(),
        edits: vec![],
        boundaries: vec![],
        base: None,
        tin: Tin::default(),
    };
    let tin = SurfaceData { definition: Definition::Tin, ..surf("TIN", &[]) };
    let surfaces = [surf("ALLPTS", &["*"]), surf("EPS", &["EP"]), surf("FIX", &["F"]), tin];
    let mut before = ruled();
    before.groups = vec![
        group("EP", &[], Rule { desc: vec!["EP*".into()], ..Default::default() }, Rule::default()),
        group("F", &[4], Rule::default(), Rule::default()),
    ];
    // Editing point 4 (in F, not an EP): ALLPTS and FIX.
    let mut after = before.clone();
    after.edit(&[4], &civil_engine::points::PointEdit { dz: Some(1.0), ..Default::default() }).unwrap();
    assert_eq!(surfaces_using(&before, &after, &[4], &surfaces), ["ALLPTS", "FIX"]);
    // A new description makes 4 an EP: EPS too.
    let mut after = before.clone();
    after.edit(&[4], &civil_engine::points::PointEdit { desc: Some("EP moved".into()), ..Default::default() }).unwrap();
    assert_eq!(surfaces_using(&before, &after, &[4], &surfaces), ["ALLPTS", "EPS", "FIX"]);
    // Deleting an EP point: it is only in `before`.
    let mut after = before.clone();
    after.delete(&[2]);
    assert_eq!(surfaces_using(&before, &after, &[2], &surfaces), ["ALLPTS", "EPS"]);
    // A rule change (no point changed): only surfaces whose groups' members differ.
    let mut after = before.clone();
    after.groups[0].include.desc = vec!["CL".into()];
    assert_eq!(surfaces_using(&before, &after, &[], &surfaces), ["EPS"]);
    assert!(surfaces_using(&before, &before, &[], &surfaces).is_empty());
}

mod desc_keys {
    use civil_engine::points::*;

    fn key(code: &str) -> DescKey {
        DescKey { code: code.into(), ..Default::default() }
    }

    fn pt(n: u32, desc: &str) -> CogoPoint {
        CogoPoint { number: n, name: None, northing: 0.0, easting: 0.0, elevation: None, desc: desc.into(), layer: None }
    }

    #[test]
    fn matching_first_word_wildcards_order_case() {
        let keys = [DescKey { layer: Some("A".into()), ..key("EP") }, DescKey { layer: Some("B".into()), ..key("EP*") }, key("TR??"), key("*")];
        let hit = |raw: &str| match_key(&keys, raw).map(|k| k.code.as_str());
        // The first word only: "EP 12" is "EP", taken by the first key.
        assert_eq!(hit("EP 12"), Some("EP"));
        assert_eq!(hit("ep"), Some("EP"));
        assert_eq!(hit("EP-left"), Some("EP*"));
        assert_eq!(hit("epx right"), Some("EP*"));
        assert_eq!(hit("TREE oak"), Some("TR??"));
        assert_eq!(hit("TREES"), Some("*"));
        assert_eq!(hit(""), Some("*"));
        assert_eq!(match_key(&keys[..3], "CL"), None);
        assert_eq!(match_key(&keys[..3], "X EP"), None);
    }

    #[test]
    fn full_description_formats() {
        assert_eq!(full_description("Edge $1", "EP 12"), "Edge 12");
        assert_eq!(full_description("$*", "  EP 12 left "), "EP 12 left");
        assert_eq!(full_description("$0-$2", "EP 12 left"), "EP-left");
        // A missing word is empty; the result is trimmed.
        assert_eq!(full_description("Edge $1", "EP"), "Edge");
        assert_eq!(full_description("$3 x", "EP 1"), "x");
        assert_eq!(full_description("Cost $", "EP"), "Cost $");
        let keys = [DescKey { full: Some("Edge $1".into()), ..key("EP*") }, key("CL")];
        assert_eq!(shown_description(&keys, "EP 7"), "Edge 7");
        assert_eq!(shown_description(&keys, "CL a"), "CL a");
        assert_eq!(shown_description(&keys, "TREE"), "TREE");
    }

    #[test]
    fn markers_parse() {
        assert_eq!(Marker::parse("plus"), Some(Marker::Plus));
        assert_eq!(Marker::parse("CIRCLE"), Some(Marker::Circle));
        assert_eq!(Marker::parse("dot"), Some(Marker::Dot));
        assert_eq!(Marker::parse("x"), Some(Marker::X));
        assert_eq!(Marker::parse("star"), None);
    }

    #[test]
    fn key_groups_on_import() {
        let keys = [DescKey { group: Some("EDGES".into()), ..key("EP*") }, key("CL")];
        let mut store = PointStore { groups: vec![PointGroup { name: "edges".into(), points: vec![9], ..Default::default() }], ..Default::default() };
        let (numbers, _) = store.add(vec![pt(1, "EP 1"), pt(2, "CL"), pt(3, "ep right"), pt(4, "TREE")], None);
        let added = store.assign_key_groups(&keys, &numbers);
        assert_eq!(added, [("edges".to_string(), 2)]);
        assert_eq!(store.groups[0].points, [9, 1, 3]);
        // Again: nothing new; a missing group is made.
        assert!(store.assign_key_groups(&keys, &numbers).is_empty());
        let keys2 = [DescKey { group: Some("Trees".into()), ..key("TREE") }];
        assert_eq!(store.assign_key_groups(&keys2, &numbers), [("Trees".to_string(), 1)]);
        assert_eq!(store.members("Trees").unwrap(), [4]);
    }

    #[test]
    fn export_raw_or_full() {
        let keys = [DescKey { full: Some("Edge, $1".into()), ..key("EP*") }];
        let pts = [pt(1, "EP 1"), pt(2, "CL")];
        let fmt = PointFormat::parse("PNED").unwrap();
        assert_eq!(format_points(&pts, &fmt), "1,0.000000,0.000000,EP 1\n2,0.000000,0.000000,CL\n");
        assert_eq!(format_points_with(&pts, &fmt, |p| shown_description(&keys, &p.desc)), "1,0.000000,0.000000,\"Edge, 1\"\n2,0.000000,0.000000,CL\n");
    }

    #[test]
    fn keys_in_json() {
        let k = DescKey { marker: Some(Marker::Circle), size: Some(0.5), ..key("EP*") };
        let j = serde_json::to_string(&k).unwrap();
        assert_eq!(j, r#"{"code":"EP*","marker":"Circle","size":0.5}"#);
        assert_eq!(serde_json::from_str::<DescKey>(r#"{"code":"CL"}"#).unwrap(), key("CL"));
    }
}

mod transforms {
    use civil_engine::points::*;

    fn store() -> PointStore {
        let pt = |n: u32, north: f64, east: f64, z: Option<f64>| CogoPoint { number: n, name: None, northing: north, easting: east, elevation: z, desc: String::new(), layer: None };
        PointStore { points: vec![pt(1, 100.0, 200.0, Some(10.0)), pt(2, 110.0, 200.0, None), pt(3, 100.0, 220.0, Some(12.0))], groups: vec![], ..Default::default() }
    }

    fn ne(s: &PointStore, n: u32) -> (f64, f64, Option<f64>) {
        let p = s.get(n).unwrap();
        (p.northing, p.easting, p.elevation)
    }

    fn close(a: (f64, f64, Option<f64>), b: (f64, f64, Option<f64>)) {
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && a.2 == b.2, "{a:?} vs {b:?}");
    }

    #[test]
    fn translation() {
        let mut s = store();
        assert_eq!(s.transform(&[1, 2], Transform::Move { dn: 5.0, de: -3.0, dz: 1.5 }), 2);
        close(ne(&s, 1), (105.0, 197.0, Some(11.5)));
        close(ne(&s, 2), (115.0, 197.0, None));
        close(ne(&s, 3), (100.0, 220.0, Some(12.0)));
    }

    #[test]
    fn rotation_90_about_a_point() {
        let mut s = store();
        // About point 1: point 3 is 20 m east, so it goes 20 m north (ccw);
        // point 2 is 10 m north, so it goes 10 m west.
        s.transform(&[1, 2, 3], Transform::Rotate { angle: 90f64.to_radians(), about: (100.0, 200.0) });
        close(ne(&s, 1), (100.0, 200.0, Some(10.0)));
        close(ne(&s, 2), (100.0, 190.0, None));
        close(ne(&s, 3), (120.0, 200.0, Some(12.0)));
    }

    #[test]
    fn scale_about_a_point_and_centroid() {
        let mut s = store();
        let c = centroid(s.points.iter()).unwrap();
        assert!((c.0 - 310.0 / 3.0).abs() < 1e-9 && (c.1 - 620.0 / 3.0).abs() < 1e-9);
        s.transform(&[2, 3], Transform::Scale { factor: 2.0, about: (100.0, 200.0) });
        close(ne(&s, 2), (120.0, 200.0, None));
        close(ne(&s, 3), (100.0, 240.0, Some(12.0)));
        close(ne(&s, 1), (100.0, 200.0, Some(10.0)));
        assert_eq!(centroid(std::iter::empty()), None);
    }
}

// --- Point styles per group (Civil 3D point group styles) ---

#[test]
fn group_styles_precedence_and_draw_off() {
    use civil_engine::points::{Labels, Marker, PointStyle, StyleUse};
    let mut s = ruled();
    // The built-in All Points group isn't part of this ordering test.
    s.groups.clear();
    let style = |marker, draw| Some(PointStyle { marker: Some(marker), draw, ..Default::default() });
    let num = |r: &str| Rule { numbers: Some(r.into()), ..Default::default() };
    // Unstyled first: skipped. EP (1-3) circle, then ALL plus: 1-3 take EP's.
    s.groups.push(group("Plain", &[1, 2, 3, 4, 5], Rule::default(), Rule::default()));
    s.groups.push(group("EP", &[], Rule { desc: vec!["EP*".into()], ..Default::default() }, Rule::default()));
    s.groups.push(group("All", &[], Rule { all: true, ..Default::default() }, Rule::default()));
    s.groups.push(group("Hide", &[], num("2,4,5"), Rule::default()));
    s.groups[1].style = style(Marker::Circle, true);
    s.groups[2].style = None;
    s.groups[3].style = style(Marker::X, false);
    let st = s.point_styles().unwrap();
    let marker = |n: u32| match st.get(&n) {
        Some(StyleUse::Style(x)) => Some(x.marker),
        Some(StyleUse::Hidden) => None,
        None => Some(None),
    };
    assert_eq!(marker(1), Some(Some(Marker::Circle)));
    // 2: EP draws it even though Hide (later, draw off) has it.
    assert_eq!(marker(2), Some(Some(Marker::Circle)));
    // 4, 5: only in Hide among styled groups: hidden. 3: EP.
    assert_eq!((marker(3), marker(4), marker(5)), (Some(Some(Marker::Circle)), None, None));

    // A draw-off group first doesn't hide a point a later styled group draws.
    s.groups[2].style = style(Marker::Plus, true);
    s.groups.swap(1, 3); // Hide, All, EP order now: Plain, Hide, All, EP
    let st = s.point_styles().unwrap();
    let m = |n: u32| match st.get(&n) { Some(StyleUse::Style(x)) => x.marker, _ => None };
    assert_eq!((m(1), m(2), m(4), m(5)), (Some(Marker::Plus), Some(Marker::Plus), Some(Marker::Plus), Some(Marker::Plus)));
    // No styled group: empty map.
    for g in &mut s.groups {
        g.style = None;
    }
    assert!(s.point_styles().unwrap().is_empty());
    assert!(!s.all_hidden());

    // all_hidden: only when every point is in draw-off styled groups only.
    s.groups[1].style = style(Marker::X, false); // Hide: 2,4,5
    assert!(!s.all_hidden());
    s.groups[2].style = style(Marker::X, false); // All, off
    assert!(s.all_hidden());
    s.groups[3].style = style(Marker::Circle, true); // EP draws 1-3
    assert!(!s.all_hidden());
    s.groups[3].style = None;
    assert!(s.all_hidden());
    assert!(!civil_engine::points::PointStore::default().all_hidden());
    for g in &mut s.groups {
        g.style = None;
    }

    assert_eq!(Labels::parse("elev,NUM").unwrap(), Labels { number: true, elevation: true, desc: false });
    assert_eq!(Labels::parse("none").unwrap(), Labels::NONE);
    assert!(Labels::parse("height").is_err() && Labels::parse("").is_err());
    assert_eq!(Labels::parse("desc").unwrap().to_string(), "desc");
}

#[test]
fn old_group_files_load_and_styles_round_trip() {
    use civil_engine::points::{LabelPos, Labels, Marker, PointStyle};
    let old: PointGroup = serde_json::from_str(r#"{"name":"EP","points":[1,2]}"#).unwrap();
    assert_eq!(old.style, None);
    let g = PointGroup { name: "T".into(), style: Some(PointStyle { marker: Some(Marker::Dot), size: Some(0.4), label_size: Some(0.3), labels: Labels { number: false, elevation: true, desc: true }, label_pos: LabelPos::SW, draw: false, color: None }), ..Default::default() };
    let back: PointGroup = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    let partial: PointGroup = serde_json::from_str(r#"{"name":"T","points":[],"style":{"marker":"Circle"}}"#).unwrap();
    assert_eq!(partial.style, Some(PointStyle { marker: Some(Marker::Circle), ..Default::default() }));
    // Part 1 files (no label_pos) load at NE, and NE isn't written.
    let part1: PointStyle = serde_json::from_str(r#"{"labels":{"number":true,"elevation":false,"desc":true},"draw":true}"#).unwrap();
    assert_eq!(part1.label_pos, LabelPos::NE);
    assert!(!serde_json::to_string(&part1).unwrap().contains("label_pos"));
    // A style saved before labels had a size loads without one, at the
    // default, and the default isn't written.
    assert_eq!(part1.label_size, None);
    assert_eq!(civil_engine::points::DEFAULT_LABEL_SIZE, 0.5);
    assert!(!serde_json::to_string(&part1).unwrap().contains("label_size"), "no label size isn't written");
    assert!(serde_json::to_string(&g).unwrap().contains("\"label_size\":0.3"));
    assert_eq!([LabelPos::parse("nw"), LabelPos::parse("SE"), LabelPos::parse("N")], [Some(LabelPos::NW), Some(LabelPos::SE), None]);
}

/// U3: a group style's colour. It is parsed from an index, `r,g,b` or
/// `BYLAYER`, written back the same, stored with the style, and a file
/// saved before it existed loads with none.
#[test]
fn a_group_styles_color_parses_and_round_trips() {
    use civil_engine::points::{PointColor, PointStyle};
    assert_eq!(PointColor::parse("3").unwrap(), Some(PointColor::Aci(3)));
    assert_eq!(PointColor::parse(" 255 ").unwrap(), Some(PointColor::Aci(255)));
    assert_eq!(PointColor::parse("255, 128,0").unwrap(), Some(PointColor::Rgb(255, 128, 0)));
    assert_eq!(PointColor::parse("0,0,0").unwrap(), Some(PointColor::Rgb(0, 0, 0)));
    for by_layer in ["BYLAYER", "bylayer", "By Layer", "by_layer", "256"] {
        assert_eq!(PointColor::parse(by_layer).unwrap(), None, "{by_layer}");
    }
    for bad in ["", "0", "257", "-1", "1,2", "1,2,3,4", "256,0,0", "red", "1.5", "a,b,c"] {
        assert!(PointColor::parse(bad).unwrap_err().to_string().contains("is not a colour"), "{bad:?}");
    }
    // As written, it reads back.
    for c in [PointColor::Aci(1), PointColor::Aci(255), PointColor::Rgb(12, 0, 255)] {
        assert_eq!(PointColor::parse(&c.to_string()).unwrap(), Some(c));
    }
    // Stored with the style; none is not written; an old file has none.
    let g = PointGroup { name: "T".into(), style: Some(PointStyle { color: Some(PointColor::Rgb(255, 128, 0)), ..Default::default() }), ..Default::default() };
    let text = serde_json::to_string(&g).unwrap();
    assert!(text.contains("\"color\""), "{text}");
    assert_eq!(serde_json::from_str::<PointGroup>(&text).unwrap(), g);
    let aci = PointStyle { color: Some(PointColor::Aci(3)), ..Default::default() };
    assert_eq!(serde_json::from_str::<PointStyle>(&serde_json::to_string(&aci).unwrap()).unwrap(), aci);
    assert!(!serde_json::to_string(&PointStyle::default()).unwrap().contains("color"));
    let old: PointStyle = serde_json::from_str(r#"{"marker":"Dot","size":0.4,"labels":{"number":true,"elevation":false,"desc":true},"draw":true}"#).unwrap();
    assert_eq!(old.color, None);
    assert!(aci.to_string().ends_with("colour 3") && !PointStyle::default().to_string().contains("colour"));
}

// --- The built-in All Points group (styles without making a group) ---

use civil_engine::points::ALL_POINTS_GROUP;

#[test]
fn import_makes_all_points_and_it_holds_every_point() {
    let mut s = PointStore::default();
    let (pts, _) = parse_points("1,10,20,100,EP\n2,11,21,101,CL\n", &pnezd()).unwrap();
    s.add(pts, None);
    assert_eq!(s.groups.len(), 1, "just the built-in");
    assert!(s.groups[0].is_all_points());
    assert_eq!(s.members(ALL_POINTS_GROUP).unwrap(), [1, 2]);
    // Every later add joins it by its rule; no upkeep.
    s.add(vec![pt(3, Some(102.0), "X")], None);
    s.add(vec![pt(4, Some(103.0), "Y")], Some("Survey"));
    assert_eq!(s.members("all points").unwrap(), [1, 2, 3, 4]);
    assert_eq!(s.groups.len(), 2, "no second built-in");
    assert!(s.groups.last().unwrap().is_all_points(), "last: lowest priority");
}

#[test]
fn adding_a_point_to_an_old_store_makes_all_points() {
    // A store from before the built-in existed: adding a point makes it,
    // still last so the store's own groups keep priority.
    let mut s = PointStore { points: vec![], groups: vec![group("G", &[], Rule { desc: vec!["EP*".into()], ..Default::default() }, Rule::default())], ..Default::default() };
    s.add(vec![pt(1, Some(1.0), "EP")], None);
    assert_eq!(s.members(ALL_POINTS_GROUP).unwrap(), [1]);
    assert_eq!(s.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["G", ALL_POINTS_GROUP]);
}

#[test]
fn old_project_load_makes_all_points() {
    use civil_engine::points::Marker;
    // `Project::points` calls `ensure_all_points` on what it reads.
    let old = r#"{"points":[{"number":1,"northing":0.0,"easting":0.0},{"number":2,"northing":1.0,"easting":1.0}],"groups":[{"name":"G","points":[1]}]}"#;
    let mut s: PointStore = serde_json::from_str(old).unwrap();
    assert!(s.ensure_all_points());
    assert_eq!(s.members(ALL_POINTS_GROUP).unwrap(), [1, 2]);
    assert!(s.groups.last().unwrap().is_all_points());
    assert!(!s.ensure_all_points(), "loading again changes nothing");

    // An old user group with that name is adopted: its style stays, its
    // rule becomes every point, and it moves last.
    let old = r#"{"points":[{"number":1,"northing":0.0,"easting":0.0}],"groups":[{"name":"all points","points":[1],"include":{"desc":["EP*"]},"style":{"marker":"Circle","draw":true}},{"name":"G","points":[1]}]}"#;
    let mut s: PointStore = serde_json::from_str(old).unwrap();
    s.ensure_all_points();
    assert_eq!(s.groups.len(), 2, "one built-in, no duplicate");
    let g = s.group(ALL_POINTS_GROUP).unwrap();
    assert_eq!(g.name, ALL_POINTS_GROUP);
    assert_eq!(g.include, Rule { all: true, ..Default::default() });
    assert_eq!(g.style.as_ref().unwrap().marker, Some(Marker::Circle));
    assert_eq!(s.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["G", ALL_POINTS_GROUP]);
}

#[test]
fn all_points_is_lowest_priority_and_cannot_be_deleted() {
    use civil_engine::points::{Marker, PointStyle, StyleUse};
    let style = |m| Some(PointStyle { marker: Some(m), ..Default::default() });
    let mut s = ruled(); // its add() made the built-in
    let i = s.group_index(ALL_POINTS_GROUP).unwrap();
    s.groups[i].style = style(Marker::X);
    // A group made later goes before it, and its style wins.
    s.push_group(group("EP", &[], Rule { desc: vec!["EP*".into()], ..Default::default() }, Rule::default()));
    let ep = s.group_index("EP").unwrap();
    s.groups[ep].style = style(Marker::Circle);
    let st = s.point_styles().unwrap();
    let marker = |n: u32| match st.get(&n) {
        Some(StyleUse::Style(x)) => x.marker,
        _ => None,
    };
    assert_eq!(marker(1), Some(Marker::Circle), "EP* in EP: the group wins");
    assert_eq!(marker(4), Some(Marker::X), "only All Points styles it");
    assert!(s.groups.last().unwrap().is_all_points());

    // Rename: the rules that name the group follow; a taken name, a blank
    // one and the built-in group are refused.
    let mut r = s.clone();
    r.push_group(group("Kerb", &[5], Rule::default(), Rule::default()));
    r.push_group(group("Uses", &[], Rule { groups: vec!["kerb".into()], ..Default::default() }, Rule { groups: vec!["Kerb".into()], ..Default::default() }));
    assert_eq!(r.rename_group("Kerb", " Kerb  left ").unwrap(), "Kerb");
    let uses = r.group("Uses").unwrap();
    assert_eq!((uses.include.groups.as_slice(), uses.exclude.groups.as_slice()), (&["Kerb left".to_string()][..], &["Kerb left".to_string()][..]));
    assert!(r.group("Kerb left").is_some_and(|g| g.points == [5]) && r.stored_group_index("Kerb").is_none());
    r.check_groups().unwrap();
    assert!(r.rename_group("Kerb left", "uses").unwrap_err().to_string().contains("already"));
    assert!(r.rename_group("Kerb left", "  ").is_err());
    assert!(r.rename_group("All Points", "Everything").unwrap_err().to_string().contains("can't be renamed"));
    assert_eq!(r.rename_group("Kerb left", "KERB LEFT").unwrap(), "Kerb left", "a change of case is a rename");

    // Delete is refused for the built-in, in any case; a plain group deletes.
    assert!(s.delete_group("all points").unwrap_err().to_string().contains("can't be deleted"));
    assert_eq!(s.delete_group("EP").unwrap().name, "EP");
    // A group another group's rule refers to is still refused.
    s.push_group(group("FIX", &[5], Rule::default(), Rule::default()));
    s.push_group(group("Ref", &[], Rule { groups: vec!["FIX".into()], ..Default::default() }, Rule::default()));
    assert!(s.delete_group("FIX").unwrap_err().to_string().contains("Ref"));
}

#[test]
fn all_points_style_yields_to_another_groups_draw_off() {
    use civil_engine::points::{Marker, PointStyle, StyleUse};
    let style = |m, draw| Some(PointStyle { marker: Some(m), draw, ..Default::default() });
    let num = |r: &str| Rule { numbers: Some(r.into()), ..Default::default() };
    let mut s = ruled(); // add() made the built-in
    // All Points draws every point with a plus; Hide has 2 and 4 drawn off.
    let i = s.group_index(ALL_POINTS_GROUP).unwrap();
    s.groups[i].style = style(Marker::Plus, true);
    s.push_group(group("Hide", &[], num("2,4"), Rule::default()));
    let hide = s.group_index("Hide").unwrap();
    s.groups[hide].style = style(Marker::X, false);
    let st = s.point_styles().unwrap();
    assert_eq!(st.get(&2), Some(&StyleUse::Hidden), "another group's draw-off wins over All Points");
    assert_eq!(st.get(&4), Some(&StyleUse::Hidden));
    for n in [1, 3, 5] {
        assert!(matches!(st.get(&n), Some(StyleUse::Style(x)) if x.marker == Some(Marker::Plus)), "{n} takes All Points");
    }
    // An unstyled group doesn't shield its points: All Points still styles them.
    s.groups[hide].style = None;
    let st = s.point_styles().unwrap();
    assert!(matches!(st.get(&2), Some(StyleUse::Style(x)) if x.marker == Some(Marker::Plus)));
}

/// A damaged point file: `NaN`, `inf` and out-of-range coordinates are not
/// points, so a file of them is an error (or a warning), never a panic.
#[test]
fn damaged_point_files_are_errors() {
    for text in ["", "\n\n", "# only a comment\n", "nothing here\n", "1,nan,0,0\n", "1,inf,0,0\n", "1,1e400,0,0\n", "1,-inf,0,0\n"] {
        assert!(parse_points(text, &pnezd()).is_err(), "{text:?}");
    }
    // A bad line among good ones is skipped with a warning.
    let (pts, warn) = parse_points("1,0,0,0\n2,NaN,0,0\n3,1,1,1\n", &pnezd()).unwrap();
    assert_eq!((pts.len(), warn.len()), (2, 1));
    // Wrong field types are a warning or a header, never a panic.
    for text in ["a,b,c\n", "1,2,3,4,5,6,7,8,9\n", "1,0,0,0,,extra\n"] {
        let _ = parse_points(text, &pnezd());
    }
}

/// A `points.json` written before locks and the next-number setting
/// existed loads with none, and neither is written while unset.
#[test]
fn old_point_files_load_unlocked() {
    let old: PointStore = serde_json::from_str(r#"{"points":[{"number":1,"northing":0.0,"easting":0.0}],"groups":[]}"#).unwrap();
    assert!(old.locked.is_empty() && old.next_number.is_none());
    let j = serde_json::to_string(&PointStore::default()).unwrap();
    assert!(!j.contains("locked") && !j.contains("next_number"), "{j}");
    let mut s = old;
    s.set_locked(&[1], true);
    s.next_number = Some(7);
    let j = serde_json::to_string(&s).unwrap();
    assert!(j.contains("\"locked\":[1]") && j.contains("\"next_number\":7"), "{j}");
    assert_eq!(serde_json::from_str::<PointStore>(&j).unwrap(), s);
}

/// Locked points keep their coordinates, numbers and descriptions: edit,
/// transform, delete and renumber all skip them, and a renumber onto a
/// locked point's number is refused and says it is locked.
#[test]
fn locked_points_are_skipped() {
    use civil_engine::points::Transform;
    let mut s = store(&[1, 2, 3, 4]);
    s.groups.push(PointGroup { name: "B".into(), points: vec![2, 4], ..Default::default() });
    assert_eq!(s.set_locked(&[2, 3, 99], true), 2, "only points that exist are locked");
    assert_eq!(s.set_locked(&[2], true), 0, "already locked");
    assert_eq!(s.locked, [2, 3], "kept sorted");
    assert!(s.is_locked(2) && s.is_locked(3) && !s.is_locked(1));

    assert_eq!(s.edit(&[1, 2, 3], &PointEdit { dz: Some(1.0), ..Default::default() }).unwrap(), 1);
    assert_eq!(s.get(1).unwrap().elevation, Some(102.0));
    assert_eq!(s.get(2).unwrap().elevation, Some(102.0), "locked point 2 unchanged");
    assert_eq!(s.get(3).unwrap().elevation, Some(103.0), "locked point 3 unchanged");

    assert_eq!(s.transform(&[2, 3, 4], Transform::Move { dn: 10.0, de: 0.0, dz: 0.0 }), 1);
    assert_eq!((s.get(2).unwrap().northing, s.get(3).unwrap().northing, s.get(4).unwrap().northing), (2.0, 3.0, 14.0));

    assert_eq!(s.renumber(&[2, 3, 4], 10).unwrap(), 1);
    assert_eq!(s.points.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3, 14]);
    assert_eq!(s.group("B").unwrap().points, [2, 14]);
    let e = s.renumber(&[1], 1).unwrap_err().to_string();
    assert!(e.contains("(locked)"), "{e}");

    let gone = s.delete(&[1, 2, 3]);
    assert_eq!(gone.iter().map(|p| p.number).collect::<Vec<_>>(), [1], "locked points are not deleted");
    assert_eq!(s.points.iter().map(|p| p.number).collect::<Vec<_>>(), [2, 3, 14]);
    assert_eq!(s.locked, [2, 3], "a kept lock stays");
    assert_eq!(s.set_locked(&[2, 3], false), 2);
    assert!(s.locked.is_empty());
}

/// The store's next number starts new points and is used for a point with
/// no number or a used one; free numbers still skip every number in use.
#[test]
fn next_number_starts_new_points() {
    let mut s = store(&[1, 2, 3, 10]);
    assert_eq!(s.next_start(), 11);
    s.next_number = Some(5);
    assert_eq!(s.next_start(), 5);
    assert_eq!(s.free_numbers(None, 3), [5, 6, 7]);
    s.next_number = Some(2);
    assert_eq!(s.free_numbers(None, 3), [4, 5, 6], "a start in use moves past used numbers");
    let p = |number: u32| CogoPoint { number, name: None, northing: 0.0, easting: 0.0, elevation: None, desc: String::new(), layer: None };
    let (numbers, renumbered) = s.add(vec![p(0), p(2)], None);
    assert_eq!((numbers, renumbered), (vec![4, 5], 1));
    s.next_number = None;
    assert_eq!(s.next_start(), 11, "unset means after the highest again");
}

/// Adding a point whose number belongs to a locked point gives it a free
/// number: an import never overwrites a locked point.
#[test]
fn adding_never_overwrites_a_locked_point() {
    let mut s = store(&[1, 2]);
    s.set_locked(&[2], true);
    let p = CogoPoint { number: 2, name: None, northing: 9.0, easting: 9.0, elevation: None, desc: "NEW".into(), layer: None };
    let (numbers, renumbered) = s.add(vec![p], None);
    assert_eq!((numbers, renumbered), (vec![3], 1));
    assert_eq!((s.get(2).unwrap().northing, s.get(2).unwrap().desc.as_str()), (2.0, "P"));
}
