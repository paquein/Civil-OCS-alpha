// SPDX-License-Identifier: GPL-3.0-only
//! Per-type editors for Subassembly Parameter values (Civil 3D Subassembly
//! Composer's input types), shared by the Subassembly Parameters table, the
//! Assembly tab's Selected piece values and the Corridor tab's overrides.
//!
//! A Number, Integer or Text value edits in the tables' own text box (an
//! expression for the numbers); a Yes/No is a tick, a Choice a dropdown of
//! its choices and a Side a Left/Right/None dropdown.

use civil_engine::subassembly::{NumberUnit, ParamType, Parameter, ParameterValue, SideValue};
use eframe::egui;

use crate::control::{self, Kind, Named as _};

/// Whether `kind` edits with a widget of its own rather than a text box.
pub(super) fn has_widget(kind: ParamType) -> bool {
    matches!(kind, ParamType::YesNo | ParamType::Choice | ParamType::Side)
}

/// The value widget for a Yes/No, Choice or Side parameter `def` showing
/// `current`; the new value when it is changed. `label` names the control
/// for the drive harness (`Parameter Curb`, `Piece value Curb`).
pub(super) fn value_widget(ui: &mut egui::Ui, id: egui::Id, label: &str, def: &Parameter, current: &ParameterValue) -> Option<ParameterValue> {
    let shown = def.shown(current);
    match def.kind {
        ParamType::YesNo => {
            let mut on = matches!(def.typed_number(current), Some(Ok(n)) if n != 0.0);
            let text = if on { "Yes" } else { "No" };
            let response = ui.checkbox(&mut on, text);
            let response = control::seen_value(response, label, Kind::Button, || shown.clone());
            // Test seam: where the tick was drawn, so a frame test can click it.
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(id, response.rect));
            response.changed().then_some(ParameterValue::Bool(on))
        }
        ParamType::Choice | ParamType::Side => {
            let options: Vec<String> = if def.kind == ParamType::Choice {
                def.choices.iter().map(|c| c.trim().to_owned()).collect()
            } else {
                SideValue::ALL.iter().map(|s| s.word().to_owned()).collect()
            };
            let mut picked = None;
            let combo = egui::ComboBox::from_id_salt(id).selected_text(shown.clone()).width(ui.available_width().max(60.0)).show_ui(ui, |ui| {
                for option in &options {
                    if ui.selectable_label(option.eq_ignore_ascii_case(&shown), option).named(&format!("{label}: {option}")).clicked() {
                        picked = Some(ParameterValue::Expression(option.clone()));
                    }
                }
            });
            control::seen_value(combo.response, label, Kind::Button, || shown.clone());
            picked.filter(|value| value != current)
        }
        _ => None,
    }
}

/// The Type dropdown of a Subassembly Parameters row; the new type when it
/// is picked.
pub(super) fn type_combo(ui: &mut egui::Ui, name: &str, kind: ParamType) -> Option<ParamType> {
    let label = format!("Parameter type {name}");
    let mut picked = None;
    let combo = egui::ComboBox::from_id_salt(("composer-parameter-type", name)).selected_text(kind.label()).width(64.0).show_ui(ui, |ui| {
        for option in ParamType::ALL {
            if ui.selectable_label(option == kind, option.label()).named(&format!("{label}: {}", option.label())).clicked() {
                picked = Some(option);
            }
        }
    });
    control::seen_value(combo.response, &label, Kind::Button, || kind.label().to_owned());
    picked.filter(|option| *option != kind)
}

/// A Number's unit dropdown (a label only: a slope stays in %); the new
/// unit when it is picked.
pub(super) fn unit_combo(ui: &mut egui::Ui, name: &str, unit: NumberUnit) -> Option<NumberUnit> {
    let label = format!("Parameter unit {name}");
    let mut picked = None;
    let combo = egui::ComboBox::from_id_salt(("composer-parameter-unit", name)).selected_text(unit.label()).width(36.0).show_ui(ui, |ui| {
        for option in NumberUnit::ALL {
            if ui.selectable_label(option == unit, option.label()).named(&format!("{label}: {}", option.label())).clicked() {
                picked = Some(option);
            }
        }
    });
    let response = combo.response.on_hover_text("What the number measures: m, % (slope) or deg. A label only.");
    control::seen_value(response, &label, Kind::Button, || unit.label().to_owned());
    picked.filter(|option| *option != unit)
}

/// A Choice's list as its box shows it: the choices joined by `, `.
pub(super) fn choices_text(choices: &[String]) -> String {
    choices.join(", ")
}

/// Read a choices box: the values between commas, trimmed; refused when
/// one is blank or two are the same.
pub(super) fn read_choices(text: &str) -> Result<Vec<String>, String> {
    let choices: Vec<String> = text.split(',').map(|c| c.trim().to_owned()).collect();
    if choices.iter().all(String::is_empty) {
        return Err("A Choice needs at least one choice.".to_owned());
    }
    if choices.iter().any(String::is_empty) {
        return Err("A choice between commas is blank.".to_owned());
    }
    for (i, c) in choices.iter().enumerate() {
        if choices[..i].iter().any(|d| d.eq_ignore_ascii_case(c)) {
            return Err(format!("'{c}' is listed twice."));
        }
    }
    Ok(choices)
}

/// `def` with a new list of choices; its value stays when still listed,
/// and becomes the first choice otherwise.
pub(super) fn with_choices(def: &Parameter, choices: Vec<String>) -> Parameter {
    let mut out = def.clone();
    let now = def.typed_text(&def.value).unwrap_or_default();
    out.value = ParameterValue::Expression(choices.iter().find(|c| c.eq_ignore_ascii_case(&now)).unwrap_or(&choices[0]).clone());
    out.choices = choices;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choices_box_reads_trimmed_values_and_refuses_blanks_and_repeats() {
        assert_eq!(read_choices(" Mountable , Barrier").unwrap(), ["Mountable", "Barrier"]);
        assert!(read_choices("A,,B").unwrap_err().contains("blank"));
        assert!(read_choices("A, a").unwrap_err().contains("twice"));
        let def = Parameter::typed("Curb", ParamType::Choice, "Barrier", vec!["Mountable".into(), "Barrier".into()]);
        assert_eq!(with_choices(&def, vec!["Barrier".into(), "Rolled".into()]).value, ParameterValue::from("Barrier"));
        assert_eq!(with_choices(&def, vec!["Rolled".into()]).value, ParameterValue::from("Rolled"));
    }
}
