// SPDX-License-Identifier: GPL-3.0-or-later
//! PKT formulas kept as the composer's value expressions (`pkt/formula.rs`).

use super::*;

/// The import with every formula worked out to a number, as before
/// expressions were kept.
fn plain(bytes: &[u8]) -> PktImport {
    import_bytes("hand.pkt", "Hand", bytes, &library(), false).expect("imports without expressions")
}

/// The piece's points in its own outward-positive frame, by name.
fn bones(sub: &Subassembly) -> Vec<(String, f64, f64)> {
    sub.bones().expect("the piece places").points
}

fn set(sub: &mut Subassembly, name: &str, value: f64) {
    let p = sub.parameters.iter_mut().find(|p| p.name == name).unwrap_or_else(|| panic!("no parameter {name}"));
    p.value = ParameterValue::Number(value);
}

fn dx_dy(import: &PktImport, point: &str) -> (ParamValue, ParamValue) {
    let p = import.subassembly.points.iter().find(|p| p.name == point).unwrap_or_else(|| panic!("no point {point}"));
    match &p.rule {
        RuleTemplate::DeltaXY { dx, dy } => (dx.clone(), dy.clone()),
        other => panic!("{point} is {other:?}"),
    }
}

fn same_places(a: &Subassembly, b: &Subassembly) {
    let (a, b) = (bones(a), bones(b));
    assert_eq!(a.len(), b.len());
    for (name, x, y) in &a {
        let (bx, by) = at(&b, name);
        assert!(close(*x, bx) && close(*y, by), "{name}: {x},{y} against {bx},{by}");
    }
}

#[test]
fn a_point_reading_is_kept_and_follows_the_point_it_reads() {
    let members = format!("{}{}", member("W", "InArgument(x:Double)"), member("D", "InArgument(x:Double)"));
    let steps = format!("{}{}", plain_point("P4", None, "[W]", "[-D]"), plain_point("P5", None, "[W/2]", "[P4.Y - 0.13]"));
    let bytes = pkt("Right", &members, &steps, &[("W", "3"), ("D", "0.2")]);
    let mut import = import(&bytes);
    assert_eq!(dx_dy(&import, "P5"), (ParamValue::Name("W/2".into()), ParamValue::Name("P4.Y - 0.13".into())));
    assert!(!import.report.notes.iter().any(|n| n.contains("worked out") || n.contains("could not be read")), "{:?}", import.report.notes);
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P5").0, 1.5) && close(at(&points, "P5").1, -0.33), "{points:?}");
    // The numbers put P5.Y at a default (the reading could not be read)
    // and its X at today's W/2.
    let then = plain(&bytes);
    assert_eq!(dx_dy(&then, "P5"), (ParamValue::Number(1.5), ParamValue::Number(0.0)));
    // Now P5 follows P4 and W.
    set(&mut import.subassembly, "D", 0.5);
    set(&mut import.subassembly, "W", 4.0);
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P5").0, 2.0) && close(at(&points, "P5").1, -0.63), "{points:?}");
}

#[test]
fn a_left_piece_mirrors_the_x_its_expressions_read() {
    let members = member("W", "InArgument(x:Double)");
    // Drawn leftward: P1 at x = -W, so Civil 3D's P1.X is negative.
    let steps = format!("{}{}", plain_point("P1", None, "[-W]", "0"), plain_point("P2", None, "[P1.X - 0.5]", "[P1.X/10]"));
    let bytes = pkt("Left", &members, &steps, &[("W", "2")]);
    let mut import = import(&bytes);
    assert_eq!(import.subassembly.side, Side::Left);
    assert_eq!(dx_dy(&import, "P2"), (ParamValue::Name("-((-P1.X) - 0.5)".into()), ParamValue::Name("(-P1.X)/10".into())));
    let points = placed(&import);
    assert!(close(at(&points, "P2_L").0, -2.5) && close(at(&points, "P2_L").1, -0.2), "{points:?}");
    set(&mut import.subassembly, "W", 3.0);
    let points = placed(&import);
    assert!(close(at(&points, "P2_L").0, -3.5) && close(at(&points, "P2_L").1, -0.3), "{points:?}");
    // A lone reading mirrors without parentheses.
    let steps = format!("{}{}", plain_point("P1", None, "[-W]", "0"), plain_point("P2", Some("P1"), "[P1.X]", "0"));
    let import = super::import(&pkt("Left", &members, &steps, &[("W", "2")]));
    assert_eq!(dx_dy(&import, "P2").0, ParamValue::Name("P1.X".into()));
    assert!(close(at(&placed(&import), "P2_L").0, -4.0));
}

#[test]
fn a_reversed_slope_expression_is_negated_as_text() {
    let members = format!("{}{}", member("G", "InArgument(asw:Grade)"), member("H", "InArgument(x:Double)"));
    let reverse = r#"<InArgument x:TypeArguments="x:Boolean" x:Key="ReverseSlopeDirection5">True</InArgument>"#;
    let steps = format!(
        "{}{}",
        plain_point("P1", None, "1", "[H]"),
        create_point(
            "CreatePoint",
            "P2",
            Some("P1"),
            "SlopeAndDeltaY",
            &format!("{}{}{reverse}", number("DeltaY5", "[-(P1.Y + 0.1)]"), number("Slope5", "[G + 0.01]")),
            &[],
        ),
    );
    let bytes = pkt("Right", &members, &steps, &[("G", "0.02"), ("H", "0.2")]);
    let mut import = import(&bytes);
    let RuleTemplate::DeltaYSlope { dy, slope } = &import.subassembly.points[1].rule else { panic!("{:?}", import.subassembly.points[1].rule) };
    assert_eq!(dy, &ParamValue::Name("-(P1.Y + 0.1)".into()));
    // Grade 0.03 is -3 %; reversed, 3 %.
    assert_eq!(slope, &ParamValue::Name("-(-((G/-100) + 0.01)*100)".into()));
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P2").0, 1.0 - 0.3 * 100.0 / 3.0) && close(at(&points, "P2").1, -0.1), "{points:?}");
    // The grade parameter is stored in percent: -4 is Civil 3D's 0.04.
    set(&mut import.subassembly, "G", -4.0);
    set(&mut import.subassembly, "H", 0.4);
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P2").0, 1.0 - 0.5 * 100.0 / 5.0) && close(at(&points, "P2").1, -0.1), "{points:?}");
}

#[test]
fn a_plain_number_used_as_a_slope_stays_named() {
    let members = format!("{}{}", member("S", "InArgument(x:Double)"), member("W", "InArgument(x:Double)"));
    let steps = create_point(
        "CreatePoint",
        "P1",
        None,
        "SlopeAndDeltaX",
        &format!("{}{}", number("Slope2", "[S]"), number("DeltaX2", "[W]")),
        &[],
    );
    let bytes = pkt("Right", &members, &steps, &[("S", "0.02"), ("W", "3")]);
    let import = import(&bytes);
    assert_eq!(
        import.subassembly.points[0].rule,
        RuleTemplate::DeltaXSlope { dx: ParamValue::Name("W".into()), slope: ParamValue::Name("-S*100".into()) }
    );
    same_places(&import.subassembly, &plain(&bytes).subassembly);
}

#[test]
fn math_functions_are_written_as_the_composers() {
    let members = format!("{}{}", member("W", "InArgument(x:Double)"), member("D", "InArgument(x:Double)"));
    let steps = plain_point("P1", None, "[Math.Max(W, 1) + Math.Abs(-D) + Math.Sqrt(W*W)]", "[Math.MIN(w, D) * 2]");
    let bytes = pkt("Right", &members, &steps, &[("W", "3"), ("D", "0.5")]);
    let mut import = import(&bytes);
    assert_eq!(
        dx_dy(&import, "P1"),
        (ParamValue::Name("max(W, 1) + abs(-D) + sqrt(W*W)".into()), ParamValue::Name("min(W, D) * 2".into()))
    );
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P1").0, 6.5) && close(at(&points, "P1").1, 1.0), "{points:?}");
    set(&mut import.subassembly, "W", 0.25);
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P1").0, 1.75) && close(at(&points, "P1").1, 0.5), "{points:?}");
}

#[test]
fn distance_and_slope_between_points_are_written_out() {
    let members = member("W", "InArgument(x:Double)");
    let steps = format!(
        "{}{}{}{}",
        plain_point("P1", None, "1", "1"),
        plain_point("P2", None, "[W]", "5"),
        plain_point("P3", None, "[P1.DistanceTo(&quot;P2&quot;)]", "[p1.SlopeTo(&quot;P2&quot;)]"),
        plain_point("P4", Some("P3"), "[AP9.DistanceTo(&quot;P2&quot;)]", "0"),
    );
    let bytes = pkt("Right", &members, &steps, &[("W", "4")]);
    let mut import = import(&bytes);
    let (dx, dy) = dx_dy(&import, "P3");
    assert_eq!(dx, ParamValue::Name("sqrt((P2.X-P1.X)*(P2.X-P1.X)+(P2.Y-P1.Y)*(P2.Y-P1.Y))".into()));
    assert_eq!(dy, ParamValue::Name("((P2.Y-P1.Y)/(P2.X-P1.X))".into()));
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P3").0, 5.0) && close(at(&points, "P3").1, 4.0 / 3.0), "{points:?}");
    set(&mut import.subassembly, "W", 1.0 + 8.0);
    let points = bones(&import.subassembly);
    assert!(close(at(&points, "P3").0, 80f64.sqrt()) && close(at(&points, "P3").1, 0.5), "{points:?}");
    // A point that is not in the file cannot be read: today's default.
    assert_eq!(dx_dy(&import, "P4").0, ParamValue::Number(0.0));
    assert!(import.report.notes.iter().any(|n| n.contains("AP9.DistanceTo") && n.contains("not a point placed before it")), "{:?}", import.report.notes);
}

#[test]
fn an_expression_the_composer_cannot_hold_is_listed_with_its_text() {
    let members = format!(
        "{}{}{}",
        member("W", "InArgument(x:Double)"),
        member("TargetA", "InArgument(asw:OffsetTarget)"),
        member("Surf", "InArgument(asw:SurfaceTarget)")
    );
    let steps = format!(
        "{}{}{}{}{}",
        plain_point("P1", None, "[TargetA.Offset - 0.5]", "0"),
        plain_point("P2", None, "[IIf(W &gt; 1, W, 2)]", "0"),
        plain_point("P3", None, "[P1.DistanceToSurface(Surf)]", "[SE.LeftOutsideLane * W]"),
        plain_point("P4", None, "[P4.X + 1]", "[P9.Y]"),
        plain_point("P5", None, "[W * 2]", "[1/(W - 3)]"),
    );
    let bytes = pkt("Right", &members, &steps, &[("W", "3")]);
    let import = import(&bytes);
    let notes = &import.report.notes;
    let listed = |text: &str, why: &str| notes.iter().any(|n| n.contains(text) && n.contains("cannot hold the expression") && n.contains(why));
    assert!(listed("TargetA.Offset - 0.5", "the target value 'TargetA.Offset'"), "{notes:?}");
    assert!(listed("IIf(W > 1, W, 2)", "IIf"), "{notes:?}");
    assert!(listed("P1.DistanceToSurface(Surf)", "P1.DistanceToSurface"), "{notes:?}");
    assert!(listed("SE.LeftOutsideLane * W", "SE.LeftOutsideLane"), "{notes:?}");
    assert!(listed("P4.X + 1", "its own point"), "{notes:?}");
    assert!(listed("P9.Y", "not a point placed before it"), "{notes:?}");
    assert!(listed("1/(W - 3)", "does not work out with the default values"), "{notes:?}");
    for point in ["P1", "P2", "P3", "P4"] {
        assert_eq!(dx_dy(&import, point), (ParamValue::Number(0.0), ParamValue::Number(0.0)), "{point}");
    }
    assert_eq!(dx_dy(&import, "P5"), (ParamValue::Name("W * 2".into()), ParamValue::Number(0.0)));
    // The piece is the one the numbers gave.
    same_places(&import.subassembly, &plain(&bytes).subassembly);
}

#[test]
fn a_second_point_of_a_name_is_read_by_its_file_name() {
    let members = member("W", "InArgument(x:Double)");
    let steps = format!(
        "{}{}{}",
        plain_point("P1", None, "[W]", "1"),
        plain_point("P1", None, "[W]", "2"),
        plain_point("P2", None, "0", "[P1.Y * 2]"),
    );
    let import = import(&pkt("Right", &members, &steps, &[("W", "3")]));
    assert_eq!(dx_dy(&import, "P2").1, ParamValue::Name("P1_2.Y * 2".into()));
    assert!(close(at(&bones(&import.subassembly), "P2").1, 4.0));
}

/// A file written before expressions were kept holds numbers and names
/// only; it reads, places and writes back as it was.
#[test]
fn a_file_imported_before_expressions_still_loads() {
    let members = member("W", "InArgument(x:Double)");
    let steps = format!("{}{}", plain_point("P1", None, "[W]", "0"), plain_point("P2", Some("P1"), "[W/2]", "[-(P1.X - 1)]"));
    let bytes = pkt("Right", &members, &steps, &[("W", "4")]);
    let old = r#"{
        "version": 2, "name": "Hand", "side": "Right",
        "parameters": [{"name": "W", "value": 4.0}],
        "points": [
            {"name": "P1", "rule": {"type": "DeltaXY", "dx": "W", "dy": 0.0}},
            {"name": "P2", "from": "P1", "rule": {"type": "DeltaXY", "dx": 2.0, "dy": 0.0}}
        ]
    }"#;
    let old: Subassembly = serde_json::from_str(old).expect("the old file reads");
    old.validate().expect("the old file is valid");
    // It is what the importer wrote then, formulas worked out (the point
    // reading went to a default).
    let then = plain(&bytes).subassembly;
    assert_eq!(old.points.iter().map(|p| &p.rule).collect::<Vec<_>>(), then.points.iter().map(|p| &p.rule).collect::<Vec<_>>());
    let again: Subassembly = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
    assert_eq!(again, old);
    // The same PKT now keeps both formulas, and its file reads back too.
    let now = import(&bytes).subassembly;
    assert_eq!(now.points[1].rule, RuleTemplate::DeltaXY { dx: ParamValue::Name("W/2".into()), dy: ParamValue::Name("-(P1.X - 1)".into()) });
    let back: Subassembly = serde_json::from_str(&serde_json::to_string(&now).unwrap()).unwrap();
    assert_eq!(back, now);
    assert!(close(at(&bones(&back), "P2").1, -3.0));
}

/// Real files, by hand only (they are never copied or committed):
/// `PKT_REAL_DIRS=<dir>[:<dir>...] cargo test -p civil_engine
/// real_pkt_files_by_hand -- --ignored --nocapture`.
///
/// Each `.pkt` is imported with its formulas worked out (as before) and
/// with them kept. Both must place every point at the same spot with the
/// file's default values, except where the old import put a point at a
/// default because it could not read a formula. Then every parameter is
/// changed and the piece must still place; the points that now differ
/// from the numbers' are the ones that follow.
#[test]
#[ignore]
fn real_pkt_files_by_hand() {
    let Ok(dirs) = std::env::var("PKT_REAL_DIRS") else { return };
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for dir in dirs.split(':').filter(|d| !d.is_empty()) {
        for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{dir}: {e}")) {
            let path = entry.expect("a directory entry").path();
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pkt")) {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut total = [0usize; 6];
    let (mut aux_points, mut aux_links, mut aux_shapes) = (0, 0, 0);
    let (mut intersections, mut multi_point_codes, mut multi_link_codes) = (0, 0, 0);
    let mut typed: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    for path in &files {
        let label = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(path).expect("the file reads");
        let before = import_bytes(&label, "Real", &bytes, &library(), false).unwrap_or_else(|e| panic!("{label}: {e}"));
        let after = import_pkt_bytes(&label, "Real", &bytes, &library()).unwrap_or_else(|e| panic!("{label}: {e}"));
        let kept = after.subassembly.points.iter().flat_map(|p| p.rule.values()).filter(|v| v.is_expression()).count();
        let count = |what: &str| after.report.notes.iter().filter(|n| n.contains(what)).count();
        let converted = count("worked out to");
        let unsupported = count("cannot hold the expression");
        let fell_back = count("could not be kept as expressions");
        let old_defaults = before.report.notes.iter().filter(|n| n.contains("could not be read")).count();

        // Where the two imports differ, point by point.
        let differ = |a: &Subassembly, b: &Subassembly| -> Result<Vec<String>> {
            let (a, b) = (a.bones()?, b.bones()?);
            let mut names = Vec::new();
            for (name, x, y) in &a.points {
                match b.points.iter().find(|p| &p.0 == name) {
                    Some((_, bx, by)) if (x - bx).abs() < 1e-9 && (y - by).abs() < 1e-9 => {}
                    _ => names.push(name.clone()),
                }
            }
            if a.points.len() != b.points.len() {
                names.push(format!("({} points against {})", a.points.len(), b.points.len()));
            }
            Ok(names)
        };
        let at_defaults = differ(&before.subassembly, &after.subassembly).unwrap_or_else(|e| panic!("{label}: {e}"));
        if !at_defaults.is_empty() && old_defaults == 0 {
            wrong.push(format!("{label}: differs at the default values at {at_defaults:?}"));
        }
        // Change every parameter, three ways.
        let mut follows = 0;
        for (scale, add) in [(1.5, 0.05), (0.6, 0.0), (1.0, 0.25)] {
            let (mut b, mut a) = (before.subassembly.clone(), after.subassembly.clone());
            for sub in [&mut b, &mut a] {
                for p in &mut sub.parameters {
                    if let ParameterValue::Number(v) = p.value {
                        p.value = ParameterValue::Number(v * scale + add);
                    }
                }
            }
            match differ(&b, &a) {
                Ok(names) => follows = follows.max(names.len()),
                Err(e) => wrong.push(format!("{label}: does not place at x{scale}+{add}: {e}")),
            }
        }
        if kept + converted + unsupported + fell_back + at_defaults.len() > 0 {
            println!(
                "{label}: kept {kept}, converted {converted}, unsupported {unsupported}, differ at defaults {} (old defaults {old_defaults}), follow {follows}{}",
                at_defaults.len(),
                if fell_back > 0 { ", FELL BACK to numbers" } else { "" }
            );
            for p in &after.subassembly.points {
                for v in p.rule.values().into_iter().filter(|v| v.is_expression()) {
                    println!("    {}: {v:?}", p.name);
                }
            }
            for n in after.report.notes.iter().filter(|n| n.contains("cannot hold the expression") || n.contains("worked out to") || n.contains("could not be kept")) {
                println!("    {n}");
            }
        }
        // Intersections are kept as Intersection rules now (the old import
        // worked them out to fixed offsets): each must sit where the fixed
        // one did at the defaults, where the old import read every formula. And every code a point or link has is
        // kept.
        let crossings: Vec<&str> = after
            .subassembly
            .points
            .iter()
            .filter(|p| p.rule.kind() == crate::subassembly::RuleKind::Intersection)
            .map(|p| p.name.as_str())
            .collect();
        intersections += crossings.len();
        if !crossings.is_empty() {
            match (before.subassembly.bones(), after.subassembly.bones()) {
                (Ok(a), Ok(b)) => {
                    for name in &crossings {
                        match (a.get(name), b.get(name)) {
                            (Some(p), Some(q)) if (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9 => {}
                            // Unless the old import put a point it reads at a default.
                            (p, q) if old_defaults == 0 => wrong.push(format!("{label}: intersection {name} moved: {p:?} -> {q:?}")),
                            _ => {}
                        }
                    }
                }
                (a, b) => wrong.push(format!("{label}: does not place: {:?} {:?}", a.err(), b.err())),
            }
            println!("{label}: {} intersection(s) kept as Intersection rules: {crossings:?}", crossings.len());
        }
        multi_point_codes += after.subassembly.points.iter().filter(|p| p.codes.len() > 1).count();
        multi_link_codes += after.subassembly.links.iter().filter(|l| l.codes.len() > 1).count();
        // Auxiliary points and links: the flag changes no position, and the
        // corridor's copy has none of them.
        let sub = &after.subassembly;
        aux_points += sub.points.iter().filter(|p| p.auxiliary).count();
        aux_links += sub.links.iter().filter(|l| l.auxiliary).count();
        aux_shapes += count("goes through an auxiliary point");
        if sub.points.iter().any(|p| p.auxiliary) {
            let mut plain = sub.clone();
            plain.points.iter_mut().for_each(|p| p.auxiliary = false);
            plain.links.iter_mut().for_each(|l| l.auxiliary = false);
            plain.shapes.clear();
            let mut no_shapes = sub.clone();
            no_shapes.shapes.clear();
            if plain.bones().ok() != no_shapes.bones().ok() {
                wrong.push(format!("{label}: the auxiliary flag moved a point"));
            }
            match sub.resolve() {
                Ok(a) => {
                    let n = a.components[0].points.iter().filter(|p| p.auxiliary).count();
                    let placed = a.place(None).map(|p| p.points.len()).unwrap_or(0);
                    let all = a.components[0].points.len();
                    println!("{label}: {n} auxiliary point(s) of {all}; {placed} placed in the section with Origin");
                }
                Err(e) => wrong.push(format!("{label}: does not resolve: {e}")),
            }
        }
        // Typed Subassembly Parameters (not a Number): each must read as
        // its type, and the piece still resolves with them.
        for p in sub.parameters.iter().filter(|p| p.kind != crate::subassembly::ParamType::Number) {
            typed.push(format!("{label}: {} {} = {}", p.kind.label(), p.name, p.shown(&p.value)));
            if let Some(problem) = p.type_problem() {
                wrong.push(format!("{label}: {problem}"));
            }
        }
        for (slot, n) in total.iter_mut().zip([kept, converted, unsupported, fell_back, at_defaults.len(), follows]) {
            *slot += n;
        }
    }
    println!(
        "{} files: kept {}, converted {}, unsupported {}, fell back {}, points differing at defaults {}, points following {}",
        files.len(),
        total[0],
        total[1],
        total[2],
        total[3],
        total[4],
        total[5]
    );
    println!("auxiliary: {aux_points} point(s), {aux_links} link(s); shapes left out for one: {aux_shapes}");
    println!("intersections kept: {intersections}; points with several codes: {multi_point_codes}; links with several codes: {multi_link_codes}");
    println!("typed parameters: {}", typed.len());
    for t in &typed {
        println!("    {t}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
