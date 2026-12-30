// SPDX-License-Identifier: GPL-3.0-or-later
//! Expressions, filters, sort, groups, totals, the template JSON and the
//! template files, on small hand-made row sets.

use super::*;
use crate::report::Cell;
use crate::test_support::TempDir;
use sources::Field;

fn ev(src: &str) -> Cell {
    let fields = |n: &str| -> Option<Cell> {
        match n {
            "Offset" => Some(Cell::Num(-3.5)),
            "FG Elevation" => Some(Cell::Num(101.25)),
            "EG Elevation" => Some(Cell::Num(100.0)),
            "Code" => Some(Cell::Text("ETW".into())),
            "Ground" => Some(Cell::Empty),
            _ => None,
        }
    };
    expr::parse(src).unwrap_or_else(|e| panic!("{src}: {e}")).eval(&fields).unwrap_or_else(|e| panic!("{src}: {e}"))
}

fn num(src: &str) -> f64 {
    match ev(src) {
        Cell::Num(v) => v,
        other => panic!("{src} gave {other:?}"),
    }
}

#[test]
fn arithmetic_follows_precedence() {
    assert_eq!(num("1 + 2 * 3"), 7.0);
    assert_eq!(num("(1 + 2) * 3"), 9.0);
    assert_eq!(num("2 ^ 3 ^ 2"), 512.0, "power is right-associative");
    assert_eq!(num("-2 ^ 2"), -4.0, "minus binds looser than power");
    assert_eq!(num("7 % 4"), 3.0);
    assert_eq!(num("10 / 4"), 2.5);
    assert_eq!(num("1e3 + .5"), 1000.5);
    assert_eq!(num("[FG Elevation] - [EG Elevation]"), 1.25);
    assert_eq!(num("abs(Offset) * 2"), 7.0);
}

#[test]
fn functions_and_logic() {
    assert_eq!(num("min(3, Offset, 9)"), -3.5);
    assert_eq!(num("max(3, Offset, 9)"), 9.0);
    assert_eq!(num("round(2.345678, 2)"), 2.35);
    assert_eq!(num("round(2.5)"), 3.0);
    assert_eq!(num("floor(-1.5) + ceil(1.2)"), 0.0);
    assert_eq!(num("sqrt(16)"), 4.0);
    assert_eq!(ev("if(Offset < 0, \"Left\", \"Right\")"), Cell::Text("Left".into()));
    assert_eq!(num("Offset >= -5 and Offset <= 5"), 1.0);
    assert_eq!(num("Offset > 0 or Code = \"etw\""), 1.0, "text compares ignoring case");
    assert_eq!(num("not (Offset < 0)"), 0.0);
    assert_eq!(num("Code != 'Crown'"), 1.0);
    assert_eq!(num("contains(Code, \"tw\")"), 1.0);
    assert_eq!(num("isempty(Ground)"), 1.0);
    assert_eq!(ev("Code & \" at \" & 12.5"), Cell::Text("ETW at 12.5".into()));
    assert_eq!(ev("Code + \"!\""), Cell::Text("ETW!".into()), "+ with text joins");
    assert_eq!(ev("\"say \"\"hi\"\"\""), Cell::Text("say \"hi\"".into()));
}

#[test]
fn empty_values_carry_through_and_never_divide_by_zero() {
    assert_eq!(ev("Ground - 100"), Cell::Empty);
    assert_eq!(ev("1 / 0"), Cell::Empty);
    assert_eq!(ev("sqrt(-1)"), Cell::Empty);
    assert_eq!(num("max(Ground, 2)"), 2.0, "min/max skip empty values");
    assert_eq!(num("Ground > 1"), 0.0);
    assert_eq!(ev("if(Ground, 1, 2)"), Cell::Num(2.0));
}

#[test]
fn bad_expressions_say_why() {
    let err = |s: &str| expr::parse(s).err().unwrap_or_else(|| panic!("{s} parsed"));
    assert!(err("").contains("empty"));
    assert!(err("1 +").contains("ends too soon"));
    assert!(err("(1 + 2").contains("not closed"));
    assert!(err("foo(1)").contains("not a function"));
    assert!(err("round()").contains("takes 1 to 2"));
    assert!(err("if(1, 2)").contains("takes 3"));
    assert!(err("[Offset").contains("not closed"));
    assert!(err("1 2").contains("out of place"));
    assert!(err("2 $ 3").contains("'$'"));
    assert!(err("\"open").contains("not closed"));
    let e = expr::parse("Missing + 1").unwrap().eval(&|_| None).unwrap_err();
    assert_eq!(e, "no field 'Missing'");
    let e = expr::parse("Code * 2").unwrap().eval(&|_| Some(Cell::Text("ETW".into()))).unwrap_err();
    assert!(e.contains("\"ETW\" is not a number"), "{e}");
    assert_eq!(expr::parse("a + [B c] * a").unwrap().fields(), ["a", "B c"]);
}

#[test]
fn filters_compare_numbers_and_text() {
    use FilterOp::*;
    let n = Cell::Num(4.0);
    assert!(Eq.test(&n, "4") && Eq.test(&n, "4.000") && !Eq.test(&n, "5"));
    assert!(Lt.test(&n, "10") && !Lt.test(&n, "4") && Le.test(&n, "4") && Gt.test(&n, "-1") && Ge.test(&n, "4"));
    assert!(Ne.test(&n, "3"));
    let t = Cell::Text("Daylight Left".into());
    assert!(Eq.test(&t, "daylight left") && Contains.test(&t, "LIGHT") && StartsWith.test(&t, "Day") && !StartsWith.test(&t, "Left"));
    assert!(IsEmpty.test(&Cell::Empty, "") && NotEmpty.test(&t, "") && IsEmpty.test(&Cell::Text(String::new()), ""));
    assert!(!Lt.test(&Cell::Empty, "10"), "an empty value is not below anything");
    assert!(Ne.test(&Cell::Empty, "3") && !Eq.test(&Cell::Empty, "3"));
}

/// Five corridor-like rows: station, code, offset, elevation.
fn set() -> RowSet {
    let mut s = RowSet::with(vec![Field::new("Station", Format::Station, 2, None), Field::new("Code", Format::Text, 0, None), Field::new("Offset", Format::Number, 3, Some("m")), Field::new("Elevation", Format::Number, 3, Some("m"))]);
    for (st, code, x, z) in [(0.0, "Crown", 0.0, 100.0), (0.0, "ETW", -3.5, 99.93), (0.0, "ETW", 3.5, 99.93), (20.0, "Crown", 0.0, 100.4), (20.0, "ETW", 3.5, 100.33)] {
        s.push(vec![st.into(), code.into(), x.into(), z.into()]);
    }
    s.header.push(("Corridor".into(), "Main".into()));
    s
}

fn meta() -> Meta {
    Meta::new("Demo", "2026-11-14")
}

#[test]
fn columns_take_their_field_format_and_an_expression_reads_earlier_columns() {
    let mut t = Template::new("Widths", SourceKind::CorridorPoints);
    t.columns = vec![
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("Code", "Code"),
        ColumnDef::expr("Out", "abs(Offset)").with_format(Format::Number, Some(1)).with_unit("m"),
        ColumnDef::expr("Out x2", "out * 2").with_format(Format::Int, None),
        ColumnDef::expr("Grade", "(Elevation - 100) / 10").with_format(Format::Percent, Some(1)),
    ];
    let ran = run(&t, &set(), &meta(), None);
    assert!(ran.problems.is_empty(), "{:?}", ran.problems);
    assert_eq!(
        ran.report.to_csv(),
        "Station,Code,Out (m),Out x2,Grade (%)\n0+000.00,Crown,0.0,0,0.0\n0+000.00,ETW,3.5,7,-0.7\n0+000.00,ETW,3.5,7,-0.7\n0+020.00,Crown,0.0,0,4.0\n0+020.00,ETW,3.5,7,3.3\n"
    );
    assert_eq!(ran.report.header, [("Project".into(), "Demo".into()), ("Source".into(), "Corridor points".into()), ("Corridor".into(), "Main".into()), ("Date".into(), "2026-11-14".into())]);
}

#[test]
fn filters_and_several_sort_keys() {
    let mut t = Template::new("Edges", SourceKind::CorridorPoints);
    t.columns = vec![ColumnDef::field("Station", "Station"), ColumnDef::field("Offset", "Offset"), ColumnDef::field("Z", "Elevation")];
    t.filters = vec![Filter { field: "Code".into(), op: FilterOp::Eq, value: "etw".into() }, Filter { field: "Z".into(), op: FilterOp::Lt, value: "100.3".into() }];
    t.sort = vec![SortKey { field: "Offset".into(), desc: true }, SortKey { field: "Station".into(), desc: false }];
    let ran = run(&t, &set(), &meta(), None);
    assert!(ran.problems.is_empty(), "{:?}", ran.problems);
    // ETW rows below 100.3: (0, -3.5), (0, 3.5); offset descending.
    assert_eq!(ran.report.to_csv(), "Station,Offset (m),Z (m)\n0+000.00,3.500,99.930\n0+000.00,-3.500,99.930\n");
    assert_eq!(ran.source_rows, 5);
}

#[test]
fn groups_with_subtotals_and_every_aggregate() {
    let mut t = Template::new("By station", SourceKind::CorridorPoints);
    t.columns = vec![
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("Code", "Code").with_total(Agg::Count),
        ColumnDef::field("Sum", "Offset").with_total(Agg::Sum),
        ColumnDef::field("Min", "Elevation").with_total(Agg::Min),
        ColumnDef::field("Max", "Elevation").with_total(Agg::Max),
        ColumnDef::field("Avg", "Offset").with_total(Agg::Avg),
    ];
    t.group_by = Some("Station".into());
    t.subtotals = true;
    t.totals = true;
    let ran = run(&t, &set(), &meta(), None);
    assert!(ran.problems.is_empty(), "{:?}", ran.problems);
    assert_eq!(
        ran.report.to_csv(),
        "Station,Code,Sum (m),Min (m),Max (m),Avg (m)\n\
         0+000.00,Crown,0.000,100.000,100.000,0.000\n\
         0+000.00,ETW,-3.500,99.930,99.930,-3.500\n\
         0+000.00,ETW,3.500,99.930,99.930,3.500\n\
         Subtotal Station: 0+000.00,3,0.000,99.930,100.000,0.000\n\
         0+020.00,Crown,0.000,100.400,100.400,0.000\n\
         0+020.00,ETW,3.500,100.330,100.330,3.500\n\
         Subtotal Station: 0+020.00,2,3.500,100.330,100.400,1.750\n\
         Total,5,3.500,99.930,100.400,0.700\n"
    );
    let groups: Vec<_> = ran.report.groups.iter().map(|g| g.name.clone().unwrap()).collect();
    assert_eq!(groups, ["Station: 0+000.00", "Station: 0+020.00"]);
}

#[test]
fn grouping_by_a_field_keeps_first_appearance_order() {
    let mut t = Template::new("By code", SourceKind::CorridorPoints);
    t.columns = vec![ColumnDef::field("Station", "Station"), ColumnDef::field("Offset", "Offset").with_total(Agg::Sum)];
    t.group_by = Some("code".into());
    t.totals = true;
    let ran = run(&t, &set(), &meta(), None);
    let groups: Vec<_> = ran.report.groups.iter().map(|g| (g.name.clone().unwrap(), g.rows.len())).collect();
    assert_eq!(groups, [("Code: Crown".to_owned(), 2), ("Code: ETW".to_owned(), 3)]);
    assert!(ran.report.to_csv().ends_with("Total,3.500\n"), "no subtotals asked for");
}

#[test]
fn problems_name_their_column_and_the_rest_still_runs() {
    let mut t = Template::new("Bad", SourceKind::CorridorPoints);
    t.columns = vec![ColumnDef::field("Station", "Station"), ColumnDef::expr("Diff", "Elevation - Nope"), ColumnDef::expr("Broken", "1 +"), ColumnDef::field("Gone", "Width"), ColumnDef::expr("Text", "Code * 2")];
    t.filters = vec![Filter { field: "Side".into(), op: FilterOp::Eq, value: "L".into() }];
    t.sort = vec![SortKey { field: "Nowhere".into(), desc: false }];
    t.group_by = Some("Zone".into());
    let ran = run(&t, &set(), &meta(), None);
    let texts: Vec<String> = ran.problems.iter().map(|p| p.text(&t)).collect();
    assert!(texts.contains(&"column 2 'Diff': no field or earlier column 'Nope'".to_owned()), "{texts:?}");
    assert!(texts.contains(&"column 3 'Broken': the expression ends too soon".to_owned()), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("column 4 'Gone': no field 'Width' in Corridor points (Station, Code")), "{texts:?}");
    assert!(texts.contains(&"column 5 'Text': \"Crown\" is not a number".to_owned()), "{texts:?}");
    assert!(texts.contains(&"filter 1: no field or column 'Side'".to_owned()), "{texts:?}");
    assert!(texts.contains(&"sort key 1: no field or column 'Nowhere'".to_owned()), "{texts:?}");
    assert!(texts.contains(&"group by: no field or column 'Zone'".to_owned()), "{texts:?}");
    assert_eq!(ran.report.len(), 5, "the rows still come, the broken columns empty");
    assert!(ran.check(&t).is_err());
    // A later column is not visible to an earlier one.
    let mut t = Template::new("Order", SourceKind::CorridorPoints);
    t.columns = vec![ColumnDef::expr("A", "B + 1"), ColumnDef::expr("B", "1")];
    assert_eq!(run(&t, &set(), &meta(), None).problems[0].message, "no field or earlier column 'B'");
}

#[test]
fn the_preview_limit_cuts_the_rows_after_sorting() {
    let mut t = Template::new("Top", SourceKind::CorridorPoints);
    t.columns = vec![ColumnDef::field("Z", "Elevation")];
    t.sort = vec![SortKey { field: "Elevation".into(), desc: true }];
    let ran = run(&t, &set(), &meta(), Some(2));
    assert_eq!(ran.report.to_csv(), "Z (m)\n100.400\n100.330\n");
}

#[test]
fn template_json_round_trips() {
    for (_, t) in examples() {
        let text = t.to_json();
        assert_eq!(Template::from_json(&text).unwrap(), t, "{text}");
    }
    let mut t = Template::new("All", SourceKind::MassHaul);
    t.params = Params { object: Some("Main".into()), from: Some(10.0), to: Some(90.0), step: Some(5.0), surface: Some("EG".into()), group: Some("SL".into()), corridor: Some("C".into()), swell: Some(1.2), shrink: Some(0.9), freehaul: Some(150.0), alignment: None };
    t.columns = vec![ColumnDef::field("Station", "Station"), ColumnDef::expr("Net", "[Adjusted Cut] - [Adjusted Fill]").with_format(Format::Number, Some(1)).with_unit("m³").with_total(Agg::Avg)];
    t.filters = vec![Filter { field: "Station".into(), op: FilterOp::NotEmpty, value: String::new() }];
    t.sort = vec![SortKey { field: "Net".into(), desc: true }];
    t.group_by = Some("Station".into());
    t.subtotals = true;
    t.notes = vec!["note".into()];
    let text = t.to_json();
    assert_eq!(Template::from_json(&text).unwrap(), t);
    // The file reads as written: a field column and an expression column.
    assert!(text.contains("\"field\": \"Station\"") && text.contains("\"expr\": \"[Adjusted Cut] - [Adjusted Fill]\""), "{text}");
    assert!(text.contains("\"source\": \"mass_haul\"") && text.contains("\"op\": \"is not empty\"") && text.contains("\"total\": \"avg\""), "{text}");
    assert!(Template::from_json("{\"version\": 99, \"title\": \"x\", \"source\": \"points\", \"columns\": []}").unwrap_err().contains("newer"));
    assert!(Template::from_json("{}").is_err());
}

#[test]
fn template_files_save_list_rename_copy_and_delete() {
    let d = TempDir::new("rc-files");
    let p = d.path();
    assert!(template_names(p).is_empty());
    let written = write_examples_once(p).unwrap();
    assert_eq!(written.len(), 4);
    assert_eq!(template_names(p)[0], "Example - Corridor top width");
    // A second visit writes nothing, even after a delete.
    delete_template(p, "Example - Corridor top width").unwrap();
    assert!(write_examples_once(p).unwrap().is_empty());
    assert_eq!(template_names(p).len(), 3);
    assert!(templates_dir(p).join("deleted").join("Example - Corridor top width.json").is_file());

    let t = Template::new("Mine", SourceKind::Points).with_all_fields();
    assert_eq!(t.columns.len(), 10);
    let path = save_template(p, "My points", &t).unwrap();
    assert_eq!(path, templates_dir(p).join("My points.json"));
    assert_eq!(load_template(p, "my_points").unwrap(), ("My points".to_owned(), t.clone()));
    assert!(name_free(p, "MY POINTS").is_err());
    assert_eq!(free_name(p, "My points"), "My points 2");
    rename_template(p, "My points", "Points 2").unwrap();
    assert!(load_template(p, "My points").unwrap_err().starts_with("No report template 'My points' ("));
    assert!(rename_template(p, "Points 2", "Example - Points near alignment").unwrap_err().contains("already exists"));
    assert!(save_template(p, "a/b", &t).unwrap_err().contains("letters, digits"));
    assert!(save_template(p, "  ", &t).is_err());

    // A user's own file of an example's name is never overwritten.
    let fresh = TempDir::new("rc-files-user");
    assert!(load_template(fresh.path(), "x").unwrap_err().contains("has none yet"));
    let mine = template_path(&templates_dir(fresh.path()), "Example - FG vs EG every 10 m");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "mine").unwrap();
    assert!(write_examples_once(fresh.path()).unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
}

/// Bug hunt (2026-11-15): a template whose name has both a real `_` and
/// spaces (`hunt_ex Example 1`) was not found from the typed
/// `hunt_ex_Example_1`, since only the typed side read `_` as a space.
#[test]
fn a_template_with_underscores_and_spaces_is_found_as_typed() {
    let t = TempDir::new("rc-names-mixed");
    let tpl = Template::new("x", SourceKind::Alignments);
    save_template(t.path(), "hunt_ex Example 1", &tpl).unwrap();
    save_template(t.path(), "Plain one", &tpl).unwrap();
    for typed in ["hunt_ex_Example_1", "HUNT_EX_EXAMPLE_1", "hunt ex example 1", "hunt_ex Example 1"] {
        assert_eq!(load_template(t.path(), typed).map(|(n, _)| n), Ok("hunt_ex Example 1".to_owned()), "{typed}");
    }
    assert_eq!(load_template(t.path(), "plain_one").map(|(n, _)| n), Ok("Plain one".to_owned()));
    assert!(load_template(t.path(), "hunt_ex_Example_2").is_err());
}
