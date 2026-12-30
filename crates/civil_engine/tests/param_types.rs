// SPDX-License-Identifier: LGPL-2.1-or-later
//! Subassembly Parameter types (Civil 3D Subassembly Composer's Double,
//! Integer, Boolean, String, Enumeration and Side): files round-trip, old
//! number-only files stay byte for byte, every type reads as a number in a
//! rule, conditions compare Text/Choice with words, Yes/No with true/false
//! and Side with left/right/none, and a corridor region's Choice override
//! switches a point's condition.

use std::collections::HashMap;

use civil_engine::corridor::{Placed, Side};
use civil_engine::subassembly::{
    AssemblyFile, Logic, Mark, NumberUnit, ParamType, ParamValue, Parameter, ParameterValue, Piece, PointTemplate, RuleTemplate, Subassembly,
    WhenEntry, ASSEMBLY_VERSION, VERSION,
};

fn pt(name: &str, from: Option<&str>, dx: ParamValue, dy: f64) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from: from.map(str::to_owned),
        rule: RuleTemplate::DeltaXY { dx, dy: ParamValue::Number(dy) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

fn choices(list: &[&str]) -> Vec<String> {
    list.iter().map(|c| (*c).to_owned()).collect()
}

/// P1 at `dx` (a rule value), P2 3 m further, placed only when `condition`
/// holds; one parameter of each type.
fn piece(dx: &str, condition: &str) -> Subassembly {
    let mut s = Subassembly {
        version: VERSION,
        name: "S".to_owned(),
        side: Side::Right,
        parameters: vec![
            Parameter { unit: NumberUnit::Distance, ..Parameter::new("Width", 3.0) },
            Parameter::typed("Lanes", ParamType::Integer, 2.0, Vec::new()),
            Parameter::typed("Curb", ParamType::YesNo, true, Vec::new()),
            Parameter::typed("Note", ParamType::Text, "Rural road", Vec::new()),
            Parameter::typed("CurbType", ParamType::Choice, "Mountable", choices(&["Mountable", "Barrier", "Rolled"])),
            Parameter::typed("Hand", ParamType::Side, "Left", Vec::new()),
        ],
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![pt("P1", None, ParamValue::Name(dx.to_owned()), 0.0), pt("P2", Some("P1"), ParamValue::Number(3.0), 0.0)],
        links: Vec::new(),
        shapes: Vec::new(),
        logic: None,
    };
    if !condition.is_empty() {
        s.set_logic(Logic::new(vec![WhenEntry { point: "P2".into(), condition: condition.into() }]));
    }
    s
}

fn placed(s: &Subassembly) -> Placed {
    s.resolve().unwrap().place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap()
}

/// Whether P2 is placed with `values` on the piece (an assembly's values).
fn p2_with(s: &Subassembly, values: Vec<Parameter>) -> bool {
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: "A".into(),
        pieces: vec![Piece { subassembly: "S".into(), side: None, attach: None, values, mirror: false }],
    };
    let asm = file.resolve(std::slice::from_ref(s)).unwrap();
    asm.place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap().get("P2_R").is_some()
}

#[test]
fn each_type_round_trips_and_old_number_files_write_unchanged() {
    let s = piece("Width", "");
    let text = serde_json::to_string_pretty(&s).unwrap();
    for needle in [
        r#""unit": "Distance""#,
        r#""type": "Integer""#,
        r#""type": "YesNo""#,
        r#""value": true"#,
        r#""type": "Text""#,
        r#""value": "Rural road""#,
        r#""type": "Choice""#,
        r#""choices": ["#,
        r#""type": "Side""#,
    ] {
        assert!(text.contains(needle), "{needle} in {text}");
    }
    let back: Subassembly = serde_json::from_str(&text).unwrap();
    assert_eq!(back, s);
    // A number parameter writes only its name and value, as before.
    let old = r#"{"name":"Width","value":3.5}"#;
    let p: Parameter = serde_json::from_str(old).unwrap();
    assert_eq!(p, Parameter::new("Width", 3.5));
    assert_eq!(serde_json::to_string(&p).unwrap(), old);
    let expr = r#"{"name":"Half","value":"Width/2"}"#;
    assert_eq!(serde_json::to_string(&serde_json::from_str::<Parameter>(expr).unwrap()).unwrap(), expr);
}

#[test]
fn every_type_reads_as_a_number_in_a_rule() {
    // Yes/No 1, Integer 2, Choice its position (Mountable 0), Side left -1.
    for (dx, want) in [("Width + Curb", 4.0), ("Lanes * Width", 6.0), ("Width + CurbType", 3.0), ("Width * Hand", -3.0), ("Curb", 1.0)] {
        let p = placed(&piece(dx, ""));
        assert!((p.get("P1_R").unwrap().0 - want).abs() < 1e-9, "{dx}: {:?}", p.get("P1_R"));
    }
    let values = piece("Width", "").parameter_values(&[]).unwrap();
    let curb_type = values.iter().find(|(n, _)| n == "CurbType").unwrap().1;
    assert_eq!(curb_type, 0.0);
    // An override that changes the type's reading changes the number.
    let barrier = [Parameter::new("CurbType", "barrier")];
    let values = piece("Width", "").parameter_values(&barrier).unwrap();
    assert_eq!(values.iter().find(|(n, _)| n == "CurbType").unwrap().1, 1.0, "any case picks the choice");
}

#[test]
fn a_value_that_does_not_fit_its_type_is_refused() {
    let mut s = piece("Width", "");
    s.parameters[1].value = ParameterValue::Number(2.5);
    assert!(s.resolve().unwrap_err().to_string().contains("not a whole number"));
    let mut s = piece("Width", "");
    s.parameters[4].value = "Curb".into();
    assert!(s.resolve().unwrap_err().to_string().contains("not one of its choices"));
    let mut s = piece("Width", "");
    s.parameters[5].value = "Up".into();
    assert!(s.resolve().unwrap_err().to_string().contains("Left, Right or None"));
    let mut s = piece("Width", "");
    s.parameters[2].value = "maybe".into();
    assert!(s.resolve().unwrap_err().to_string().contains("Yes/No"));
    let mut s = piece("Width", "");
    s.parameters[4].choices.push("barrier".into());
    assert!(s.resolve().unwrap_err().to_string().contains("twice"));
    // An Integer's expression must come out whole.
    let mut s = piece("Width", "");
    s.parameters[1].value = "Width / 2".into();
    assert!(s.resolve().unwrap_err().to_string().contains("not a whole number"));
    // An assembly value is read by the subassembly's type too.
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: "A".into(),
        pieces: vec![Piece { subassembly: "S".into(), side: None, attach: None, values: vec![Parameter::new("CurbType", "Gutter")], mirror: false }],
    };
    assert!(file.resolve(&[piece("Width", "")]).unwrap_err().to_string().contains("not one of its choices"));
}

#[test]
fn conditions_compare_each_type_with_its_words() {
    // Choice and Text with words, `=` and `!=`, any case.
    let s = piece("Width", "CurbType = Barrier");
    assert!(!p2_with(&s, vec![]), "Mountable is not Barrier");
    assert!(p2_with(&s, vec![Parameter::new("CurbType", "Barrier")]));
    let s = piece("Width", "CurbType != Mountable and Curb = true");
    assert!(!p2_with(&s, vec![]));
    assert!(p2_with(&s, vec![Parameter::new("CurbType", "Rolled")]));
    assert!(!p2_with(&s, vec![Parameter::new("CurbType", "Rolled"), Parameter::new("Curb", false)]));
    let s = piece("Width", "Note = rural");
    assert!(!p2_with(&s, vec![]), "a Text compares whole");
    assert!(p2_with(&s, vec![Parameter::new("Note", "Rural")]));
    // Yes/No alone, and compared with false.
    assert!(p2_with(&piece("Width", "Curb"), vec![]));
    assert!(p2_with(&piece("Width", "Curb = false"), vec![Parameter::new("Curb", false)]));
    // Side with left/right/none, and against the piece's own side.
    let s = piece("Width", "Hand = left");
    assert!(p2_with(&s, vec![]));
    assert!(!p2_with(&s, vec![Parameter::new("Hand", "Right")]));
    assert!(p2_with(&piece("Width", "Hand = none"), vec![Parameter::new("Hand", "None")]));
    assert!(p2_with(&piece("Width", "Hand = side"), vec![Parameter::new("Hand", "Right")]), "the piece is placed on the right");
    // A word that is no choice, with no Text read, is still refused.
    let mut s = piece("Width", "");
    let e = s.set_condition("P2", Some("Lanes = Gutter")).unwrap_err().to_string();
    assert!(e.contains("not a parameter"), "{e}");
    // The composer offers each type's words.
    assert_eq!(s.parameters[4].condition_words(), ["Mountable", "Barrier", "Rolled"]);
    assert_eq!(s.parameters[5].condition_words(), ["left", "right", "none"]);
}

#[test]
fn a_type_change_keeps_what_reads_and_defaults_the_rest() {
    let s = piece("Width", "");
    let width = &s.parameters[0];
    assert_eq!(width.retyped(ParamType::Integer).value, ParameterValue::Number(3.0));
    assert_eq!(width.retyped(ParamType::YesNo).value, ParameterValue::Bool(true));
    let choice = width.retyped(ParamType::Choice);
    assert_eq!((choice.value.clone(), choice.choices.len()), (ParameterValue::from("Choice1"), 2));
    assert_eq!(choice.unit, NumberUnit::None);
    assert_eq!(s.parameters[4].retyped(ParamType::Text).value, ParameterValue::from("Mountable"));
    assert!(s.parameters[4].retyped(ParamType::Text).choices.is_empty());
    assert_eq!(s.parameters[2].shown(&ParameterValue::Bool(false)), "No");
    assert_eq!(s.parameters[5].read_override("right").unwrap(), ParameterValue::from("Right"));
    assert!(s.parameters[1].read_override("2.5").unwrap_err().contains("whole"));
    assert!(s.parameters[4].read_override("Gutter").is_err());
}
