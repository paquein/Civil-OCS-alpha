// SPDX-License-Identifier: GPL-3.0-only
//! The composer's Assign section (composer plan, phase 4): the named
//! numbers and generic targets of the open piece, and the target slots a
//! point is assigned to in the Selection panel.
//!
//! Named numbers are what a rule value can name instead of a number
//! (`Width`, `-AX`). Renaming one follows every rule that uses it, signed
//! references included, and deleting one is refused while a point's rule
//! still names it, so no rule is left pointing at a value that is not
//! there. Targets are the generic slots a piece declares (`Edge` as an
//! offset, `Ground` as a surface); a point is assigned to one, or to an
//! elevation slot as well, in the Selection panel. The engine decides what
//! fits: an assignment it refuses stays in the point's draft, is shown
//! beside the fields, and blocks Save as a rule value that does not read
//! does today.
//!
//! This is a child of `composer` (so it reaches the window's private
//! state); `composer.rs` keeps only small hooks into it.

use crate::control::{self, Kind, Named as _};
use std::collections::HashMap;

use civil_engine::subassembly::{
    expression_name, ConditionName, NumberUnit, ParamType, ParamValue, Parameter, ParameterValue, RuleTemplate, Subassembly, TargetDef, TargetKind,
};
use civil_engine::corridor::ORIGIN;
use eframe::egui::{self, RichText};

use super::{apply_point_draft, param_types, section, ComposerApp, Draft, OpenDoc, PointDraft, Status};
use crate::theme;

/// The kinds the target lists offer, in the order they are shown.
const TARGET_KINDS: [TargetKind; 3] = [TargetKind::Offset, TargetKind::Elevation, TargetKind::Surface];

/// The target name box's id, so an Add that found it empty can put the
/// focus back on it.
fn target_name_box() -> egui::Id {
    egui::Id::new("composer-new-target-name")
}

/// A row being renamed: the name the file has and the text typed.
#[derive(Debug, Clone, PartialEq)]
struct Rename {
    from: String,
    text: String,
    /// Focus is taken on the box's first frame, not every frame.
    focused: bool,
}

/// One value cell's text as typed, and what it last read as. The cell keeps
/// its text while the file's value is the one it was shown with; an undo, a
/// rename or another change of that value puts the file's own text back.
#[derive(Debug, Clone)]
pub(super) struct ValueEdit {
    pub(super) text: String,
    /// The value the text was shown for, or was last applied as.
    pub(super) stored: ParameterValue,
    /// Why the text does not read. The file keeps its last value and the
    /// cell shows the reason until it is fixed.
    pub(super) error: Option<String>,
}

impl ValueEdit {
    pub(super) fn new(stored: &ParameterValue) -> Self {
        Self { text: value_text(stored), stored: stored.clone(), error: None }
    }
}

/// A value as its cell shows it: a number as the shortest text that reads
/// back to it, an expression as the file writes it.
pub(super) fn value_text(value: &ParameterValue) -> String {
    match value {
        ParameterValue::Number(number) => format!("{number}"),
        ParameterValue::Expression(text) => text.clone(),
        ParameterValue::Bool(b) => if *b { "Yes" } else { "No" }.to_owned(),
    }
}

/// Read a value cell's text as `name`'s value: a finite number, or an
/// expression. It is accepted when the piece resolves with it in place —
/// every parameter is checked, since a new value can break another one.
/// `overrides` are the piece's own values, as the assembly tab passes them.
/// Nothing is changed either way.
pub(super) fn read_value(
    text: &str,
    sub: &Subassembly,
    name: &str,
    overrides: &[Parameter],
) -> Result<ParameterValue, String> {
    let Some(def) = sub.parameters.iter().find(|parameter| parameter.name == name) else {
        return Err(format!("No Subassembly Parameter '{name}' is in this piece."));
    };
    if !def.kind.numeric() {
        // A Text is its text as typed; a Yes/No, Choice or Side must read
        // as one of its values.
        let Some(value) = def.parse_value(text) else {
            let words = def.condition_words();
            return Err(format!("'{}' is not a {} value ({}).", text.trim(), def.kind.label(), words.join(", ")));
        };
        return match sub.parameter_problem(name, &value, overrides) {
            Some(problem) => Err(problem),
            None => Ok(value),
        };
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("A value is needed.".to_owned());
    }
    // `inf`, `nan` and `infinity` parse as f64 but are no finite number, and
    // they spell parameter names: only a finite parse is a number, and
    // anything else is read as an expression (which refuses `1e999` as not
    // finite, naming the formula).
    let value = match text.parse::<f64>() {
        Ok(number) if number.is_finite() => ParameterValue::Number(number),
        _ => ParameterValue::Expression(text.to_owned()),
    };
    // A number is checked like an expression: it can break another
    // parameter (`A = 10/B` with `B` typed 0), and the reason names it.
    match sub.parameter_problem(name, &value, overrides) {
        Some(problem) => Err(problem),
        None => Ok(value),
    }
}

/// A value box's id, so a test can type into it as the panel draws it.
fn parameter_value_box(name: &str) -> egui::Id {
    egui::Id::new(("composer-parameter-value", name))
}

/// The Assign section's inputs, kept between frames.
#[derive(Debug)]
pub(super) struct AssignState {
    new_parameter: String,
    rename_parameter: Option<Rename>,
    /// Each named number's value box, kept between frames so a value that
    /// does not read yet stays typed with its reason beside it.
    value_edits: HashMap<String, ValueEdit>,
    /// Each Choice parameter's choices box (`A, B, C`), kept like the
    /// value boxes.
    choice_edits: HashMap<String, ValueEdit>,
    new_target: String,
    new_target_kind: TargetKind,
    rename_target: Option<Rename>,
    /// An Add found the target name box empty: give it the focus back on the
    /// next frame, so the name can be typed without clicking the box.
    focus_new_target: bool,
}

impl Default for AssignState {
    fn default() -> Self {
        Self {
            new_parameter: String::new(),
            rename_parameter: None,
            value_edits: HashMap::new(),
            choice_edits: HashMap::new(),
            new_target: String::new(),
            new_target_kind: TargetKind::Offset,
            rename_target: None,
            focus_new_target: false,
        }
    }
}

impl AssignState {
    /// Forget what was being typed: another file opened.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Close any rename box that is open, and let the value boxes take the
    /// restored values. A drawing step's Undo or Redo puts the whole piece
    /// back, so a box may name a row that is gone.
    pub(super) fn clear_renames(&mut self) {
        self.rename_parameter = None;
        self.rename_target = None;
        self.value_edits.clear();
        self.choice_edits.clear();
    }

    /// Open both rename boxes, for the drawing-history test (the boxes are
    /// opened from the panel otherwise).
    #[cfg(test)]
    pub(super) fn open_renames(&mut self) {
        self.rename_parameter = Some(Rename { from: "Width".to_owned(), text: "Half".to_owned(), focused: false });
        self.rename_target = Some(Rename { from: "Edge".to_owned(), text: "EOP".to_owned(), focused: false });
    }

    /// Whether a rename box is open.
    #[cfg(test)]
    pub(super) fn renaming(&self) -> bool {
        self.rename_parameter.is_some() || self.rename_target.is_some()
    }
}

/// What an Assign action changed, for the status line and for keeping the
/// Selection panel's draft in step with a rename.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Done {
    ParameterAdded(String),
    ParameterRenamed { from: String, to: String },
    ParameterDeleted(String),
    ParameterTyped { name: String, kind: ParamType },
    TargetAdded { name: String, kind: TargetKind },
    TargetRenamed { from: String, to: String },
    TargetDeleted(String),
    TargetKindChanged { name: String, kind: TargetKind },
}

impl Done {
    fn message(&self) -> String {
        match self {
            Self::ParameterAdded(name) => format!("Added Subassembly Parameter '{name}'. Set its value in the box beside it."),
            Self::ParameterRenamed { from, to } => {
                format!("Renamed Subassembly Parameter '{from}' to '{to}'; every rule and expression using it follows.")
            }
            Self::ParameterDeleted(name) => format!("Deleted Subassembly Parameter '{name}'."),
            Self::ParameterTyped { name, kind } => format!("Subassembly Parameter '{name}' is now {}.", kind.label()),
            Self::TargetAdded { name, kind } => format!("Added target '{name}' ({}).", kind_label(*kind)),
            Self::TargetRenamed { from, to } => {
                format!("Renamed target '{from}' to '{to}'; every point using it follows.")
            }
            Self::TargetDeleted(name) => format!("Deleted target '{name}'."),
            Self::TargetKindChanged { name, kind } => format!("Target '{name}' is now {}.", kind_label(*kind)),
        }
    }
}

/// One button a named-number row or the add row asked for.
#[derive(Debug, Clone, PartialEq)]
enum ParameterAction {
    Add(String),
    StartRename(String),
    CommitRename,
    CancelRename,
    Delete(String),
    SetType(String, ParamType),
    SetUnit(String, NumberUnit),
    SetChoices(String, Vec<String>),
}

/// One button a target row or the add row asked for.
#[derive(Debug, Clone, PartialEq)]
enum TargetAction {
    Add { name: String, kind: TargetKind },
    StartRename(String),
    CommitRename,
    CancelRename,
    Delete(String),
    SetKind { name: String, kind: TargetKind },
}

impl ComposerApp {
    /// The Subassembly Parameters and Targets sections of the right panel:
    /// the piece's named numbers and generic targets, added, renamed,
    /// deleted and valued in place. Shown while a piece is open.
    pub(super) fn assign_panel(&mut self, ui: &mut egui::Ui) {
        let mut outcome: Option<Result<Done, String>> = None;
        let Some(doc) = &mut self.open else { return };
        let state = &mut self.assign;
        let count = doc.sub.parameters.len().to_string();
        section::section(ui, "parameters", "Subassembly Parameters", &count, |ui| parameters_section(ui, doc, state, &mut outcome));
        let count = doc.sub.targets.len().to_string();
        section::section(ui, "targets", "Targets", &count, |ui| targets_section(ui, doc, state, &mut outcome));
        let Some(outcome) = outcome else { return };
        match outcome {
            Ok(done) => self.assign_done(done),
            Err(error) => self.status = Some(Status::error(error)),
        }
    }

    /// What an Assign action changed: keep the Selection panel's draft in
    /// step with a rename, check its target pick again after a kind change,
    /// and say what changed.
    fn assign_done(&mut self, done: Done) {
        match &done {
            Done::ParameterRenamed { from, to } => self.follow_parameter_rename(from, to),
            Done::TargetRenamed { from, to } => self.follow_target_rename(from, to),
            Done::TargetKindChanged { .. } => self.recheck_target_draft(),
            _ => {}
        }
        self.status = Some(Status::info(done.message()));
    }

    /// A target's kind changed, so a pick the engine refused may fit now:
    /// put the open point draft's targets on the file again, the same check
    /// a pick makes. It applies them, or keeps the engine's reason.
    fn recheck_target_draft(&mut self) {
        let Some(doc) = self.open.as_mut() else { return };
        let Some(Draft::Point(draft)) = self.edit.as_mut() else { return };
        apply_point_draft(draft, doc);
    }

    /// A named number was renamed in the file: the Selection panel's draft
    /// still shows the old name in its rule text, so carry the rename into
    /// the fields being typed as well (a later edit would otherwise send the
    /// engine a name that is no longer there).
    fn follow_parameter_rename(&mut self, old: &str, new: &str) {
        if let Some(Draft::Point(draft)) = &mut self.edit {
            for text in draft.values.iter_mut() {
                follow_reference(text, old, new);
            }
        }
    }

    /// A target was renamed in the file: the draft's target fields follow,
    /// so the Selection panel shows the name the file now has.
    fn follow_target_rename(&mut self, old: &str, new: &str) {
        if let Some(Draft::Point(draft)) = &mut self.edit {
            if draft.targets.target.as_deref() == Some(old) {
                draft.targets.target = Some(new.to_owned());
            }
            if draft.targets.elevation_target.as_deref() == Some(old) {
                draft.targets.elevation_target = Some(new.to_owned());
            }
        }
    }
}

/// The point's target slots, picked from the piece's declared targets. The
/// first slot takes any target; the elevation slot takes elevation targets
/// only, as the engine requires. Returns whether a pick changed.
pub(super) fn point_targets(ui: &mut egui::Ui, draft: &mut PointDraft, sub: &Subassembly) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Target").size(theme::font::SMALL).color(theme::TEXT_DIM));
        changed |= target_combo(ui, "composer-point-target", "Target", sub, &mut draft.targets.target, &TARGET_KINDS);
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Elevation target").size(theme::font::SMALL).color(theme::TEXT_DIM));
        changed |= target_combo(
            ui,
            "composer-point-elevation-target",
            "Elevation target",
            sub,
            &mut draft.targets.elevation_target,
            &[TargetKind::Elevation],
        );
    });
    if changed {
        draft.targets.dirty = true;
    }
    if let Some(error) = &draft.targets.error {
        ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
    }
    changed
}

/// One target picker: "(none)" and the declared targets whose kind is in
/// `kinds`, each with its kind shown.
fn target_combo(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    sub: &Subassembly,
    selected: &mut Option<String>,
    kinds: &[TargetKind],
) -> bool {
    let mut changed = false;
    let selected_text = match selected {
        Some(name) => target_label(sub, name),
        None => "(none)".to_owned(),
    };
    let shown = selected_text.clone();
    let combo = egui::ComboBox::from_id_salt(id).selected_text(selected_text).width(126.0).show_ui(ui, |ui| {
        if ui.selectable_label(selected.is_none(), "(none)").named(&format!("{label}: (none)")).clicked() {
            *selected = None;
            changed = true;
        }
        for target in &sub.targets {
            if !kinds.contains(&target.kind) {
                continue;
            }
            let item = format!("{} ({})", target.name, kind_label(target.kind));
            if ui.selectable_label(selected.as_deref() == Some(target.name.as_str()), item).named(&format!("{label}: {}", target.name)).clicked() {
                *selected = Some(target.name.clone());
                changed = true;
            }
        }
    });
    control::seen_value(combo.response, label, Kind::Button, || shown);
    changed
}

/// A target's name in a picker, with its kind when the target is declared.
fn target_label(sub: &Subassembly, name: &str) -> String {
    match sub.targets.iter().find(|target| target.name == name) {
        Some(target) => format!("{} ({})", target.name, kind_label(target.kind)),
        None => name.to_owned(),
    }
}

fn kind_label(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Offset => "Offset",
        TargetKind::Elevation => "Elevation",
        TargetKind::Surface => "Surface",
    }
}

fn parameters_section(
    ui: &mut egui::Ui,
    doc: &mut OpenDoc,
    state: &mut AssignState,
    outcome: &mut Option<Result<Done, String>>,
) {
    let name_width = section::name_width(ui);
    if doc.sub.parameters.is_empty() {
        section::hint(ui, "None. A rule value can be a number or one of these (Width, -AX).");
    } else {
        section::table_header(ui, "Name", name_width, "Value");
    }
    let mut actions: Vec<ParameterAction> = Vec::new();
    for index in 0..doc.sub.parameters.len() {
        let name = doc.sub.parameters[index].name.clone();
        if state.rename_parameter.as_ref().is_some_and(|rename| rename.from == name) {
            let rename = state.rename_parameter.as_mut().expect("just checked");
            let mut commit = false;
            let mut cancel = false;
            rename_row(ui, rename, &mut commit, &mut cancel);
            if commit {
                actions.push(ParameterAction::CommitRename);
            } else if cancel {
                actions.push(ParameterAction::CancelRename);
            }
            continue;
        }
        let def = doc.sub.parameters[index].clone();
        let stored = def.value.clone();
        // The box keeps what is typed when it does not read yet; it takes
        // the file's text when the file's value changes under it (an undo,
        // a rename, or another edit).
        let draft = state.value_edits.entry(name.clone()).or_insert_with(|| ValueEdit::new(&stored));
        if draft.stored != stored {
            *draft = ValueEdit::new(&stored);
        }
        section::table_row(ui, &name, name_width, |ui| {
            if section::icon_button(ui, section::DELETE_ICON, "Delete this Subassembly Parameter", &format!("Delete parameter {name}")) {
                actions.push(ParameterAction::Delete(name.clone()));
            }
            if section::icon_button(ui, section::RENAME_ICON, "Rename it; the rules that use it follow", &format!("Rename parameter {name}")) {
                actions.push(ParameterAction::StartRename(name.clone()));
            }
            if let Some(kind) = param_types::type_combo(ui, &name, def.kind) {
                actions.push(ParameterAction::SetType(name.clone(), kind));
            }
            if def.kind == ParamType::Number {
                if let Some(unit) = param_types::unit_combo(ui, &name, def.unit) {
                    actions.push(ParameterAction::SetUnit(name.clone(), unit));
                }
            }
            if param_types::has_widget(def.kind) {
                let picked = param_types::value_widget(ui, parameter_value_box(&name), &format!("Parameter {name}"), &def, &stored);
                if let Some(value) = picked {
                    match read_value(&value_text(&value), &doc.sub, &name, &[]) {
                        Ok(value) if set_parameter_value(&mut doc.sub, &name, value.clone()).is_ok() => {
                            draft.error = None;
                            draft.stored = value;
                            recalc(doc);
                        }
                        Ok(_) => {}
                        Err(error) => draft.error = Some(error),
                    }
                }
                return;
            }
            let response = ui.add(
                egui::TextEdit::singleline(&mut draft.text)
                    .id(parameter_value_box(&name))
                    .desired_width(ui.available_width()),
            );
            let response = control::seen_value(response, &format!("Parameter {name}"), Kind::Field, || draft.text.clone());
            if response.changed() {
                // A number or an expression: a bad one stays in the box with
                // its reason and the file keeps its last value.
                match read_value(&draft.text, &doc.sub, &name, &[]) {
                    Ok(value) => {
                        draft.error = None;
                        if value != stored && set_parameter_value(&mut doc.sub, &name, value.clone()).is_ok() {
                            draft.stored = value;
                            recalc(doc);
                        }
                    }
                    Err(error) => draft.error = Some(error),
                }
            }
        });
        if let Some(error) = &draft.error {
            ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
        }
        if def.kind == ParamType::Choice {
            // The Choice's list, edited as `A, B, C`: a list that does not
            // read stays in the box with its reason.
            let listed = ParameterValue::Expression(param_types::choices_text(&def.choices));
            let edit = state.choice_edits.entry(name.clone()).or_insert_with(|| ValueEdit::new(&listed));
            if edit.stored != listed {
                *edit = ValueEdit::new(&listed);
            }
            section::table_row(ui, "  choices", name_width, |ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut edit.text)
                        .id(parameter_choices_box(&name))
                        .hint_text("Choice1, Choice2")
                        .desired_width(ui.available_width()),
                );
                let response = response.on_hover_text("The values this Choice can take, between commas");
                let response = control::seen_value(response, &format!("Parameter choices {name}"), Kind::Field, || edit.text.clone());
                if response.changed() {
                    match param_types::read_choices(&edit.text) {
                        Ok(choices) => {
                            edit.error = None;
                            actions.push(ParameterAction::SetChoices(name.clone(), choices));
                        }
                        Err(error) => edit.error = Some(error),
                    }
                }
            });
            if let Some(error) = &edit.error {
                ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
            }
        }
    }
    ui.add_space(theme::space::XXS);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Add").named("Add parameter").on_hover_text("Add a Subassembly Parameter of this name").clicked() {
                actions.push(ParameterAction::Add(state.new_parameter.clone()));
            }
            let r = ui.add(
                egui::TextEdit::singleline(&mut state.new_parameter)
                    .hint_text("New parameter name")
                    .desired_width(ui.available_width()),
            );
            control::seen_value(r, "New parameter name", Kind::Field, || state.new_parameter.clone());
        });
    });

    for action in actions {
        match action {
            ParameterAction::Add(text) => match add_parameter(&mut doc.sub, &text) {
                Ok(name) => {
                    state.new_parameter.clear();
                    recalc(doc);
                    *outcome = Some(Ok(Done::ParameterAdded(name)));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
            ParameterAction::StartRename(name) => {
                state.rename_parameter = Some(Rename { from: name.clone(), text: name, focused: false });
            }
            ParameterAction::CommitRename => {
                let Some(rename) = state.rename_parameter.take() else { continue };
                match rename_parameter(&mut doc.sub, &rename.from, &rename.text) {
                    Ok(name) => {
                        // The row, and its value box, now goes by the new name.
                        state.value_edits.remove(&rename.from);
                        recalc(doc);
                        *outcome = Some(Ok(Done::ParameterRenamed { from: rename.from, to: name }));
                    }
                    Err(error) => {
                        // Keep the box open with what was typed so it can be fixed.
                        state.rename_parameter = Some(Rename { focused: true, ..rename });
                        *outcome = Some(Err(error));
                    }
                }
            }
            ParameterAction::CancelRename => state.rename_parameter = None,
            ParameterAction::SetType(name, kind) => match retype_parameter(&mut doc.sub, &name, |p| p.retyped(kind)) {
                Ok(()) => {
                    state.value_edits.remove(&name);
                    state.choice_edits.remove(&name);
                    recalc(doc);
                    *outcome = Some(Ok(Done::ParameterTyped { name, kind }));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
            ParameterAction::SetUnit(name, unit) => {
                if let Err(error) = retype_parameter(&mut doc.sub, &name, |p| Parameter { unit, ..p.clone() }) {
                    *outcome = Some(Err(error));
                }
            }
            ParameterAction::SetChoices(name, choices) => {
                match retype_parameter(&mut doc.sub, &name, |p| param_types::with_choices(p, choices.clone())) {
                    Ok(()) => {
                        state.value_edits.remove(&name);
                        recalc(doc);
                    }
                    Err(error) => {
                        if let Some(edit) = state.choice_edits.get_mut(&name) {
                            edit.error = Some(error);
                        }
                    }
                }
            }
            ParameterAction::Delete(name) => match delete_parameter(&mut doc.sub, &name) {
                Ok(()) => {
                    state.value_edits.remove(&name);
                    recalc(doc);
                    *outcome = Some(Ok(Done::ParameterDeleted(name)));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
        }
    }
}

fn targets_section(
    ui: &mut egui::Ui,
    doc: &mut OpenDoc,
    state: &mut AssignState,
    outcome: &mut Option<Result<Done, String>>,
) {
    let name_width = section::name_width(ui);
    if doc.sub.targets.is_empty() {
        section::hint(ui, "None. A point is assigned to one in the Properties window.");
    } else {
        section::table_header(ui, "Name", name_width, "Kind");
    }
    let mut actions: Vec<TargetAction> = Vec::new();
    for index in 0..doc.sub.targets.len() {
        let name = doc.sub.targets[index].name.clone();
        if state.rename_target.as_ref().is_some_and(|rename| rename.from == name) {
            let rename = state.rename_target.as_mut().expect("just checked");
            let mut commit = false;
            let mut cancel = false;
            rename_row(ui, rename, &mut commit, &mut cancel);
            if commit {
                actions.push(TargetAction::CommitRename);
            } else if cancel {
                actions.push(TargetAction::CancelRename);
            }
            continue;
        }
        let target = &mut doc.sub.targets[index];
        let mut kind = target.kind;
        let shown = target.name.clone();
        section::table_row(ui, &shown, name_width, |ui| {
            if section::icon_button(ui, section::DELETE_ICON, "Delete this target", &format!("Delete target {}", target.name)) {
                actions.push(TargetAction::Delete(target.name.clone()));
            }
            if section::icon_button(ui, section::RENAME_ICON, "Rename it; the points that use it follow", &format!("Rename target {}", target.name)) {
                actions.push(TargetAction::StartRename(target.name.clone()));
            }
            let combo = egui::ComboBox::from_id_salt(format!("composer-target-kind-{index}"))
                .selected_text(kind_label(kind))
                .width(ui.available_width().min(96.0))
                .show_ui(ui, |ui| {
                    for choice in TARGET_KINDS {
                        if ui.selectable_label(kind == choice, kind_label(choice)).named(&format!("Kind of {}: {}", target.name, kind_label(choice))).clicked() {
                            kind = choice;
                        }
                    }
                });
            control::seen_value(combo.response, &format!("Kind of {}", target.name), Kind::Button, || kind_label(kind).to_owned());
        });
        if kind != target.kind {
            actions.push(TargetAction::SetKind { name: target.name.clone(), kind });
        }
    }
    ui.add_space(theme::space::XXS);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Add").named("Add target").on_hover_text("Add a target of this name and kind").clicked() {
                actions.push(TargetAction::Add { name: state.new_target.clone(), kind: state.new_target_kind });
            }
            let combo = egui::ComboBox::from_id_salt("composer-new-target-kind")
                .selected_text(kind_label(state.new_target_kind))
                .width(ui.available_width().min(84.0))
                .show_ui(ui, |ui| {
                    for choice in TARGET_KINDS {
                        if ui.selectable_label(state.new_target_kind == choice, kind_label(choice)).named(&format!("New target kind: {}", kind_label(choice))).clicked() {
                            state.new_target_kind = choice;
                        }
                    }
                });
            control::seen_value(combo.response, "New target kind", Kind::Button, || kind_label(state.new_target_kind).to_owned());
            let name_box = ui.add(
                egui::TextEdit::singleline(&mut state.new_target)
                    .id(target_name_box())
                    .hint_text("New target")
                    .desired_width(ui.available_width()),
            );
            let name_box = control::seen_value(name_box, "New target name", Kind::Field, || state.new_target.clone());
            if state.focus_new_target {
                name_box.request_focus();
                state.focus_new_target = false;
            }
        });
    });

    for action in actions {
        match action {
            TargetAction::Add { name, kind } => match add_target_from_row(&mut doc.sub, state, &name, kind) {
                Ok(name) => {
                    state.new_target.clear();
                    recalc(doc);
                    *outcome = Some(Ok(Done::TargetAdded { name, kind }));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
            TargetAction::StartRename(name) => {
                state.rename_target = Some(Rename { from: name.clone(), text: name, focused: false });
            }
            TargetAction::CommitRename => {
                let Some(rename) = state.rename_target.take() else { continue };
                match rename_target(&mut doc.sub, &rename.from, &rename.text) {
                    Ok(name) => {
                        recalc(doc);
                        *outcome = Some(Ok(Done::TargetRenamed { from: rename.from, to: name }));
                    }
                    Err(error) => {
                        state.rename_target = Some(Rename { focused: true, ..rename });
                        *outcome = Some(Err(error));
                    }
                }
            }
            TargetAction::CancelRename => state.rename_target = None,
            TargetAction::Delete(name) => match delete_target(&mut doc.sub, &name) {
                Ok(()) => {
                    recalc(doc);
                    *outcome = Some(Ok(Done::TargetDeleted(name)));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
            TargetAction::SetKind { name, kind } => match set_target_kind(&mut doc.sub, &name, kind) {
                Ok(()) => {
                    recalc(doc);
                    *outcome = Some(Ok(Done::TargetKindChanged { name, kind }));
                }
                Err(error) => *outcome = Some(Err(error)),
            },
        }
    }
}

/// The one-line rename box, with Enter or OK committing and Esc or Cancel
/// dropping it. The flags say which was asked for.
fn rename_row(ui: &mut egui::Ui, rename: &mut Rename, commit: &mut bool, cancel: &mut bool) {
    // Right to left from the row's end, so OK and Cancel stay inside a
    // narrow panel and the box takes what is left.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let cancel_pressed = ui.button("Cancel").named("Cancel").clicked();
            let ok_pressed = ui.button("OK").named("OK").clicked();
            let response = ui.add(egui::TextEdit::singleline(&mut rename.text).desired_width(ui.available_width()));
            let response = control::seen_value(response, "Rename box", Kind::Field, || rename.text.clone());
            if !rename.focused {
                crate::ui_kit::focus_selected(ui, &response, &rename.text);
                rename.focused = true;
            }
            let (enter, escape) = ui.input(|input| (input.key_pressed(egui::Key::Enter), input.key_pressed(egui::Key::Escape)));
            if ok_pressed || (response.lost_focus() && enter) {
                *commit = true;
            } else if cancel_pressed || (response.has_focus() && escape) {
                *cancel = true;
            }
        });
    });
}

/// Place the bones again after a value or a list changed, so the canvas
/// follows live; why they cannot be placed shows in the panel as usual.
fn recalc(doc: &mut OpenDoc) {
    doc.bones = doc.sub.bones().map_err(|error| error.to_string());
}

// ---------------------------------------------------------------------------
// Named numbers
// ---------------------------------------------------------------------------

/// A name a rule can reference: letters, digits, `_` and `.`, not a number
/// (the engine would read `3` as a number, not as this name), and not one of
/// the words a rule reads as logic (`and`, `or`, `not`: `not + 1` would read
/// as 0, and a rename or delete could not follow it in an expression). Old
/// files that already hold such a name still load.
fn parameter_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Give the Subassembly Parameter a name.".to_owned());
    }
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
        return Err(format!("The name '{name}' can use letters, digits, '_' and '.' only."));
    }
    if name.parse::<f64>().is_ok() {
        return Err(format!("The name '{name}' is a number; a rule would read it as one."));
    }
    if matches!(name, "and" | "or" | "not") {
        return Err(format!(
            "The name '{name}' is a word a rule reads as logic; a Subassembly Parameter cannot be named 'and', 'or' or 'not'."
        ));
    }
    Ok(name.to_owned())
}

/// Add a named number, at 0 until its value box is used.
fn add_parameter(sub: &mut Subassembly, name: &str) -> Result<String, String> {
    let name = parameter_name(name)?;
    if sub.parameters.iter().any(|parameter| parameter.name == name) {
        return Err(format!("A Subassembly Parameter '{name}' is already here."));
    }
    sub.parameters.push(Parameter::new(name.clone(), ParameterValue::Number(0.0)));
    Ok(name)
}

/// Change parameter `name`'s definition (its type, unit or choices) with
/// `change`. Refused, leaving the piece as it was, when the piece placed
/// before and no longer does (a condition compares it with a word its new
/// type cannot hold, say), with the resolver's reason.
fn retype_parameter(sub: &mut Subassembly, name: &str, change: impl FnOnce(&Parameter) -> Parameter) -> Result<(), String> {
    let Some(index) = sub.parameters.iter().position(|parameter| parameter.name == name) else {
        return Err(format!("No Subassembly Parameter '{name}' is in this piece."));
    };
    let placed = sub.resolve().is_ok();
    let before = sub.parameters[index].clone();
    sub.parameters[index] = change(&before);
    if let Some(problem) = sub.parameters[index].type_problem() {
        sub.parameters[index] = before;
        return Err(problem);
    }
    if placed {
        if let Err(error) = sub.resolve() {
            sub.parameters[index] = before;
            return Err(format!("Cannot change Subassembly Parameter '{name}': {error}"));
        }
    }
    Ok(())
}

/// A choices box's id, so a test can type into it.
fn parameter_choices_box(name: &str) -> egui::Id {
    egui::Id::new(("composer-parameter-choices", name))
}

/// Set a named number's value; the caller places the bones again, so the
/// view follows it live.
fn set_parameter_value(sub: &mut Subassembly, name: &str, value: ParameterValue) -> Result<(), String> {
    if let ParameterValue::Number(number) = &value {
        if !number.is_finite() {
            return Err(format!("The value of '{name}' must be a finite number."));
        }
    }
    let Some(parameter) = sub.parameters.iter_mut().find(|parameter| parameter.name == name) else {
        return Err(format!("No Subassembly Parameter '{name}' is in this piece."));
    };
    parameter.value = value;
    Ok(())
}

/// Rename a named number and every rule value or expression that names it
/// (`Width`, `-Width`, `+Width` keep their sign; expressions follow the
/// whole name, in the resolver's exact case).
fn rename_parameter(sub: &mut Subassembly, old: &str, new: &str) -> Result<String, String> {
    let new = parameter_name(new)?;
    if sub.parameters.iter().any(|parameter| parameter.name != old && parameter.name == new) {
        return Err(format!("A Subassembly Parameter '{new}' is already here."));
    }
    if !sub.parameters.iter().any(|parameter| parameter.name == old) {
        return Err(format!("No Subassembly Parameter '{old}' is in this piece."));
    }
    if new == old {
        return Ok(new);
    }
    // An expression that names the parameter must follow the rename, and
    // the expression reader can only spell the names it can read. Refuse
    // such a new name rather than leave the expression refused.
    let users: Vec<&str> = sub
        .parameters
        .iter()
        .filter(|parameter| parameter.name != old && parameter.uses(old))
        .map(|parameter| parameter.name.as_str())
        .collect();
    if !users.is_empty() && !expression_name(&new) {
        let names = name_list(&users);
        let (parameter_word, verb) = if users.len() == 1 { ("Parameter", "uses") } else { ("Parameters", "use") };
        return Err(format!(
            "Cannot rename Subassembly Parameter '{old}' to '{new}': Subassembly {parameter_word} {names} {verb} it in an expression, and an expression can only name ASCII letters, digits and '_', starting with a letter or '_'."
        ));
    }
    if matches!(new.as_str(), "side" | "left" | "right") {
        if let Some(reader) = sub.condition_readers(ConditionName::Parameter, old).first() {
            return Err(format!(
                "Cannot rename Subassembly Parameter '{old}' to '{new}': the condition of point '{reader}' reads it, and in a condition '{new}' means the piece's side."
            ));
        }
    }
    if !expression_name(&new) {
        if let Some(reader) = sub.condition_readers(ConditionName::Parameter, old).first() {
            return Err(format!(
                "Cannot rename Subassembly Parameter '{old}' to '{new}': the condition of point '{reader}' reads it, and a condition can only name ASCII letters, digits and '_', starting with a letter or '_'."
            ));
        }
    }
    for parameter in &mut sub.parameters {
        if parameter.name == old {
            parameter.name = new.clone();
        }
    }
    for point in &mut sub.points {
        for value in rule_values_mut(&mut point.rule) {
            rename_reference(value, old, &new);
        }
    }
    for parameter in &mut sub.parameters {
        parameter.follow_rename(old, &new);
    }
    sub.rename_in_conditions(ConditionName::Parameter, old, &new);
    Ok(new)
}

/// Delete a named number, unless a point's rule or another parameter's
/// expression still names it: then the refusal names the users.
fn delete_parameter(sub: &mut Subassembly, name: &str) -> Result<(), String> {
    let mut users: Vec<String> = Vec::new();
    for point in &sub.points {
        if rule_uses(&point.rule, name) {
            users.push(format!("point '{}'", point.name));
        }
    }
    for parameter in &sub.parameters {
        if parameter.name != name && parameter.uses(name) {
            users.push(format!("Subassembly Parameter '{}'", parameter.name));
        }
    }
    for reader in sub.condition_readers(ConditionName::Parameter, name) {
        users.push(format!("the condition of point '{reader}'"));
    }
    if !users.is_empty() {
        let verb = if users.len() == 1 { "uses" } else { "use" };
        return Err(format!(
            "Cannot delete Subassembly Parameter '{name}': {} {verb} it.",
            join_names(&users)
        ));
    }
    let Some(index) = sub.parameters.iter().position(|parameter| parameter.name == name) else {
        return Err(format!("No Subassembly Parameter '{name}' is in this piece."));
    };
    sub.parameters.remove(index);
    Ok(())
}

/// `items` quoted and joined for a refusal: `A`, `A and B`, `A, B and C`.
fn join_names(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// [`join_names`] for bare names, each in quotes.
fn name_list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    join_names(&quoted)
}

/// The values of a rule, for walking them.
fn rule_values(rule: &RuleTemplate) -> Vec<&ParamValue> {
    rule.values()
}

/// [`rule_values`], for a rule a rename is written through.
fn rule_values_mut(rule: &mut RuleTemplate) -> Vec<&mut ParamValue> {
    rule.values_mut()
}

/// Whether a rule value names `name`, with or without a sign.
fn names(value: &ParamValue, name: &str) -> bool {
    let ParamValue::Name(text) = value else { return false };
    let text = text.trim();
    text == name || text.strip_prefix('-').or_else(|| text.strip_prefix('+')) == Some(name) || value.expression_reads(name)
}

fn rule_uses(rule: &RuleTemplate, name: &str) -> bool {
    rule_values(rule).into_iter().any(|value| names(value, name))
}

/// Follow a named number's rename through one rule value, keeping the sign.
fn rename_reference(value: &mut ParamValue, old: &str, new: &str) {
    let ParamValue::Name(text) = value else { return };
    let trimmed = text.trim();
    let replacement = if trimmed == old {
        Some(new.to_owned())
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (rest == old).then(|| format!("-{new}"))
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (rest == old).then(|| format!("+{new}"))
    } else {
        None
    };
    if let Some(replacement) = replacement {
        replace_trimmed(text, &replacement);
    } else {
        // An expression that reads it (`Width-0.1`).
        value.follow_rename(old, new, false);
    }
}

/// Follow a rename through a rule field's typed text (a `PointDraft`'s
/// depth, width or slope), keeping any whitespace the user typed.
fn follow_reference(text: &mut String, old: &str, new: &str) {
    let trimmed = text.trim();
    let replacement = if trimmed == old {
        Some(new.to_owned())
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (rest == old).then(|| format!("-{new}"))
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (rest == old).then(|| format!("+{new}"))
    } else {
        None
    };
    if let Some(replacement) = replacement {
        replace_trimmed(text, &replacement);
    }
}

/// Put `replacement` in place of the trimmed text, keeping the whitespace
/// around it as it was typed.
fn replace_trimmed(text: &mut String, replacement: &str) {
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len();
    let updated = format!("{}{replacement}{}", &text[..start], &text[end..]);
    *text = updated;
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

/// A target's name: anything but empty (PKT names may hold spaces).
fn target_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Give the target a name.".to_owned());
    }
    Ok(name.to_owned())
}

fn add_target(sub: &mut Subassembly, name: &str, kind: TargetKind) -> Result<String, String> {
    let name = target_name(name)?;
    if sub.targets.iter().any(|target| target.name == name) {
        return Err(format!("A target '{name}' is already here."));
    }
    sub.targets.push(TargetDef { name: name.clone(), kind });
    Ok(name)
}

/// `Add` in the Targets section: add the target, and when the name box was
/// empty, ask for the focus back on it (the row takes it next frame).
fn add_target_from_row(
    sub: &mut Subassembly,
    state: &mut AssignState,
    name: &str,
    kind: TargetKind,
) -> Result<String, String> {
    if name.trim().is_empty() {
        state.focus_new_target = true;
    }
    add_target(sub, name, kind)
}

/// Rename a target and the point slots that name it.
fn rename_target(sub: &mut Subassembly, old: &str, new: &str) -> Result<String, String> {
    let new = target_name(new)?;
    if sub.targets.iter().any(|target| target.name != old && target.name == new) {
        return Err(format!("A target '{new}' is already here."));
    }
    if !sub.targets.iter().any(|target| target.name == old) {
        return Err(format!("No target '{old}' is in this piece."));
    }
    if new != old {
        if let Some(reader) = sub.condition_readers(ConditionName::Target, old).first() {
            if !expression_name(&new) {
                return Err(format!(
                    "Cannot rename target '{old}' to '{new}': the condition of point '{reader}' reads it, and a condition can only name ASCII letters, digits and '_', starting with a letter or '_'."
                ));
            }
            if new == ORIGIN || sub.points.iter().any(|point| point.name == new) {
                return Err(format!(
                    "Cannot rename target '{old}' to '{new}': the condition of point '{reader}' reads it, and '{new}' is a point's name, which a condition reads as the point."
                ));
            }
        }
    }
    let Some(target) = sub.targets.iter_mut().find(|target| target.name == old) else {
        return Err(format!("No target '{old}' is in this piece."));
    };
    if new != old {
        target.name = new.clone();
    }
    for point in &mut sub.points {
        if point.target.as_deref() == Some(old) {
            point.target = Some(new.clone());
        }
        if point.elevation_target.as_deref() == Some(old) {
            point.elevation_target = Some(new.clone());
        }
    }
    sub.rename_in_conditions(ConditionName::Target, old, &new);
    Ok(new)
}

/// Delete a target, unless a point uses it: then the refusal names that
/// point (unassign it in the Selection panel first).
fn delete_target(sub: &mut Subassembly, name: &str) -> Result<(), String> {
    if let Some(point) = sub
        .points
        .iter()
        .find(|point| point.target.as_deref() == Some(name) || point.elevation_target.as_deref() == Some(name))
    {
        return Err(format!("Cannot delete target '{name}': point '{}' uses it.", point.name));
    }
    if let Some(reader) = sub.condition_readers(ConditionName::Target, name).first() {
        return Err(format!("Cannot delete target '{name}': the condition of point '{reader}' reads it."));
    }
    let Some(index) = sub.targets.iter().position(|target| target.name == name) else {
        return Err(format!("No target '{name}' is in this piece."));
    };
    sub.targets.remove(index);
    Ok(())
}

/// Change a target's kind. The engine says what fits; a change that would
/// leave a point's slot unusable is refused, naming the point, and the old
/// kind stays.
fn set_target_kind(sub: &mut Subassembly, name: &str, kind: TargetKind) -> Result<(), String> {
    let Some(index) = sub.targets.iter().position(|target| target.name == name) else {
        return Err(format!("No target '{name}' is in this piece."));
    };
    let before = sub.targets[index].kind;
    if before == kind {
        return Ok(());
    }
    sub.targets[index].kind = kind;
    let users: Vec<String> = sub
        .points
        .iter()
        .filter(|point| point.target.as_deref() == Some(name) || point.elevation_target.as_deref() == Some(name))
        .map(|point| point.name.clone())
        .collect();
    for point in users {
        if let Some(problem) = sub.target_problem(&point) {
            sub.targets[index].kind = before;
            return Err(format!("Cannot make target '{name}' {}: {problem}", kind_label(kind).to_lowercase()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::composer::Selection;

    use civil_engine::corridor::Side;
    use civil_engine::subassembly::{Mark, PointTemplate, VERSION};
    use civil_engine::test_support::TempDir;

    fn number(value: f64) -> ParamValue {
        ParamValue::Number(value)
    }

    fn point(name: &str, rule: RuleTemplate) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: Vec::new(),
            line_by_name: false,
            from: None,
            rule,
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        }
    }

    /// A lane whose width names the named number `Width`, with one target of
    /// each kind declared.
    fn lane() -> Subassembly {
        Subassembly {
            version: VERSION,
            name: "Lane".to_owned(),
            side: Side::Right,
            parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))],
            targets: vec![
                TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset },
                TargetDef { name: "Road".to_owned(), kind: TargetKind::Elevation },
                TargetDef { name: "Ground".to_owned(), kind: TargetKind::Surface },
            ],
            geometry: Vec::new(),
            points: vec![point(
                "P1",
                RuleTemplate::WidthSlope { width: ParamValue::Name("Width".to_owned()), slope: number(-2.0) },
            )],
            links: Vec::new(),
            shapes: Vec::new(),
            logic: None,
        }
    }

    /// An app with `lane()` in its library and open.
    fn app() -> (TempDir, ComposerApp) {
        let dir = TempDir::new("composer-assign");
        lane().save(&dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_file(&dir.join("Lane.json"));
        (dir, app)
    }

    /// Pick targets in the Selection panel's draft and apply it, as the
    /// panel does after a pick.
    fn edit_target(app: &mut ComposerApp, picking: impl FnOnce(&mut PointDraft)) {
        let Some(Draft::Point(mut draft)) = app.edit.take() else { panic!("no point draft is open") };
        picking(&mut draft);
        draft.targets.dirty = true;
        let doc = app.open.as_mut().expect("a file is open");
        apply_point_draft(&mut draft, doc);
        app.edit = Some(Draft::Point(draft));
    }

    fn draft_point(app: &ComposerApp) -> &PointDraft {
        match app.edit.as_ref().expect("a draft is open") {
            Draft::Point(draft) => draft,
            other => panic!("expected a point draft, got {other:?}"),
        }
    }

    #[test]
    fn named_numbers_are_added_and_names_that_do_not_read_are_refused() {
        let mut sub = lane();
        assert_eq!(add_parameter(&mut sub, " Pave ").unwrap(), "Pave", "the name is trimmed");
        assert_eq!(
            sub.parameters.last().unwrap(),
            &Parameter::new("Pave".to_owned(), ParameterValue::Number(0.0)),
            "a new named number starts at 0"
        );
        // Empty, a number (a rule would read it as one), a bad character, a
        // word a rule reads as logic, and a name already here are all refused.
        for bad in ["", "   ", "3", "1e3", "my width", "a-b", "and", "or", "not"] {
            assert!(add_parameter(&mut sub, bad).is_err(), "'{bad}' should be refused");
        }
        assert!(add_parameter(&mut sub, "Width").is_err(), "a taken name is refused");
        // The words are refused whole and in that case only; a longer word or
        // another case is still a name.
        assert_eq!(add_parameter(&mut sub, "android").unwrap(), "android");
        assert_eq!(add_parameter(&mut sub, "Not").unwrap(), "Not");
        assert_eq!(sub.parameters.len(), 4, "only the good ones were added");
    }

    #[test]
    fn a_named_number_value_change_moves_the_bones_live() {
        let (_dir, mut app) = app();
        let doc = app.open.as_mut().expect("a file is open");
        let (x, y) = doc.bones.as_ref().unwrap().get("P1").unwrap();
        assert!((x - 3.5).abs() < 1e-9 && (y + 0.07).abs() < 1e-9, "({x}, {y})");
        set_parameter_value(&mut doc.sub, "Width", ParameterValue::Number(5.0)).unwrap();
        recalc(doc);
        let (x, y) = doc.bones.as_ref().unwrap().get("P1").unwrap();
        assert!((x - 5.0).abs() < 1e-9 && (y + 0.1).abs() < 1e-9, "({x}, {y})");
        assert!(set_parameter_value(&mut doc.sub, "Width", ParameterValue::Number(f64::NAN)).is_err());
        assert!(set_parameter_value(&mut doc.sub, "Gone", ParameterValue::Number(1.0)).is_err());
    }

    #[test]
    fn a_value_cell_reads_a_number_or_an_expression_and_a_bad_one_changes_nothing() {
        let sub = lane();
        // A number, with room around it; a number that is not finite is
        // refused rather than stored.
        assert_eq!(read_value(" 4.25 ", &sub, "Width", &[]).unwrap(), ParameterValue::Number(4.25));
        assert!(read_value("1e999", &sub, "Width", &[]).unwrap_err().contains("finite"));
        assert!(read_value("   ", &sub, "Width", &[]).unwrap_err().contains("A value is needed"));
        // An expression over the piece's other values reads as written, and
        // the resolver's reasons come back for the rest: an unknown name, a
        // cycle, a missing parameter, and a name in another case.
        let expression = read_value("3.5*2", &sub, "Width", &[]).unwrap();
        assert_eq!(expression, ParameterValue::Expression("3.5*2".to_owned()));
        let error = read_value("Nope*2", &sub, "Width", &[]).unwrap_err();
        assert!(error.contains("'Nope'"), "the resolver's reason: {error}");
        let error = read_value("Width*2", &sub, "Width", &[]).unwrap_err();
        assert!(error.contains("cycle"), "{error}");
        let error = read_value("width*2", &sub, "Width", &[]).unwrap_err();
        assert!(error.contains("cycle") || error.contains("'width'"), "case matters: {error}");
        assert!(read_value("1", &sub, "Gone", &[]).unwrap_err().contains("No Subassembly Parameter"));
        // Nothing above touched the piece.
        assert_eq!(sub.parameters[0].value, ParameterValue::Number(3.5));
    }

    /// A value is checked with the whole piece around it: a number that
    /// breaks another parameter is refused, naming it, in the subassembly
    /// tab and in the assembly tab with the piece's own values.
    #[test]
    fn a_value_that_breaks_another_parameter_is_refused_in_both_tabs() {
        let mut sub = lane();
        sub.parameters.push(Parameter::new("Half".to_owned(), ParameterValue::Expression("Width+1".to_owned())));
        assert_eq!(read_value("4", &sub, "Width", &[]).unwrap(), ParameterValue::Number(4.0));
        // The assembly tab gives Half an expression that divides by Width.
        let piece = [Parameter::new("Half".to_owned(), ParameterValue::Expression("10/Width".to_owned()))];
        assert_eq!(read_value("4", &sub, "Width", &piece).unwrap(), ParameterValue::Number(4.0));
        let error = read_value("0", &sub, "Width", &piece).unwrap_err();
        assert!(error.contains("Parameter 'Half'"), "the broken parameter is named: {error}");
        assert!(error.contains("not a finite number"), "{error}");
        // The file keeps its last value; the check changed nothing.
        assert_eq!(sub.parameters[0].value, ParameterValue::Number(3.5));
        assert_eq!(sub.parameters[1].value, ParameterValue::Expression("Width+1".to_owned()));
    }

    /// `inf`, `nan` and `infinity` are parameter names, not numbers: only a
    /// finite parse is stored as a number, and anything else is read as an
    /// expression that may follow such a name.
    #[test]
    fn a_parameter_named_inf_nan_or_infinity_can_be_used_in_a_value() {
        let mut sub = lane();
        sub.parameters.push(Parameter::new("inf".to_owned(), ParameterValue::Number(2.0)));
        sub.parameters.push(Parameter::new("nan".to_owned(), ParameterValue::Number(3.0)));
        sub.parameters.push(Parameter::new("infinity".to_owned(), ParameterValue::Number(4.0)));
        let expression = |text: &str| ParameterValue::Expression(text.to_owned());
        assert_eq!(read_value("inf", &sub, "Width", &[]).unwrap(), expression("inf"));
        assert_eq!(read_value("nan*2", &sub, "Width", &[]).unwrap(), expression("nan*2"));
        assert_eq!(read_value("infinity", &sub, "Width", &[]).unwrap(), expression("infinity"));
        // A number too large to be finite is still refused, naming the formula.
        assert!(read_value("1e999", &sub, "Width", &[]).unwrap_err().contains("not a finite number"));
        // A parameter written as itself is a cycle, even when its name is `inf`.
        assert!(read_value("inf", &sub, "inf", &[]).unwrap_err().contains("cycle"));
    }

    /// A new or imported piece starts with fresh value boxes: the file just
    /// left can hold the same name and value, and its bad text would stay.
    #[test]
    fn a_new_or_imported_piece_drops_the_last_files_value_boxes() {
        let (dir, mut app) = app();
        let bad = ValueEdit { text: "nope".to_owned(), stored: ParameterValue::Number(3.5), error: Some("bad".to_owned()) };
        app.assign.value_edits.insert("Width".to_owned(), bad.clone());
        app.draw.new_name = "Other".to_owned();
        app.start_new_subassembly();
        assert!(app.assign.value_edits.is_empty(), "a new piece starts fresh");
        app.assign.value_edits.insert("Width".to_owned(), bad);
        let lines = dir.path().join("lines.json");
        std::fs::write(&lines, r#"{"lines":[{"points":[[0,0],[0,2]],"closed":false}]}"#).unwrap();
        app.open_imported(&lines);
        assert!(app.open.is_some(), "the imported piece opened");
        assert!(app.assign.value_edits.is_empty(), "an imported piece starts fresh");
    }

    /// The value box as the panel draws it: text typed into it reads and the
    /// bones follow; text that does not read stays in the box with its
    /// reason and the file keeps its last value.
    /// The Subassembly Parameters table edits each type its own way: a tick
    /// for a Yes/No, an editable list for a Choice, plain text for a Text;
    /// the bones follow a Yes/No a rule reads.
    #[test]
    fn the_parameters_table_edits_each_type_its_own_way() {
        let (_dir, mut app) = app();
        {
            let doc = app.open.as_mut().expect("a file is open");
            doc.sub.parameters.push(Parameter::typed("Curb", ParamType::YesNo, false, Vec::new()));
            doc.sub.parameters.push(Parameter::typed("CurbType", ParamType::Choice, "Mountable", vec!["Mountable".into(), "Barrier".into()]));
            doc.sub.parameters.push(Parameter::typed("Note", ParamType::Text, "", Vec::new()));
            doc.sub.parameters.push(Parameter::typed("Hand", ParamType::Side, "Left", Vec::new()));
            doc.sub.points[0].rule = RuleTemplate::WidthSlope { width: ParamValue::Name("Width + Curb".to_owned()), slope: number(-2.0) };
            recalc(doc);
        }
        let mut state = AssignState::default();
        // Start the list box empty, so the typed text does not depend on
        // where the cursor would sit.
        state.choice_edits.insert(
            "CurbType".to_owned(),
            ValueEdit { text: String::new(), stored: ParameterValue::from("Mountable, Barrier"), error: None },
        );
        state.value_edits.insert("Note".to_owned(), ValueEdit { text: String::new(), stored: ParameterValue::from(""), error: None });
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(420.0, 900.0));
        let run = |events: Vec<egui::Event>, doc: &mut OpenDoc, state: &mut AssignState| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut outcome = None;
            let mut output = ctx.run_ui(input, |ui| parameters_section(ui, doc, state, &mut outcome));
            output.textures_delta.clear();
            outcome
        };
        let doc = app.open.as_mut().expect("a file is open");
        run(Vec::new(), doc, &mut state);
        let x = |doc: &OpenDoc| doc.bones.as_ref().expect("the bones place").get("P1").unwrap().0;
        assert!((x(doc) - 3.5).abs() < 1e-9, "Curb is No: {}", x(doc));
        // Tick the Yes/No: the file takes true and the bones move by 1.
        let tick: egui::Rect = ctx.data(|d| d.get_temp(parameter_value_box("Curb"))).expect("the tick is drawn");
        let at = tick.center();
        let click = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        run(vec![egui::Event::PointerMoved(at), click(true)], doc, &mut state);
        run(vec![click(false)], doc, &mut state);
        assert_eq!(doc.sub.parameters[1].value, ParameterValue::Bool(true));
        assert!((x(doc) - 4.5).abs() < 1e-9, "Curb is Yes: {}", x(doc));
        // A new list for the Choice: its value is no longer listed, so it
        // takes the first choice.
        ctx.memory_mut(|memory| memory.request_focus(parameter_choices_box("CurbType")));
        run(vec![egui::Event::Text("Barrier, Rolled".to_owned())], doc, &mut state);
        assert_eq!(doc.sub.parameters[2].choices, ["Barrier", "Rolled"]);
        assert_eq!(doc.sub.parameters[2].value, ParameterValue::from("Barrier"));
        // A list that repeats a choice stays in the box with its reason.
        run(vec![egui::Event::Text(", barrier".to_owned())], doc, &mut state);
        assert!(state.choice_edits["CurbType"].error.as_deref().is_some_and(|e| e.contains("twice")));
        assert_eq!(doc.sub.parameters[2].choices, ["Barrier", "Rolled"], "the file keeps its list");
        // A Text takes what is typed as text, not as an expression.
        ctx.memory_mut(|memory| memory.request_focus(parameter_value_box("Note")));
        run(vec![egui::Event::Text("Width * 2".to_owned())], doc, &mut state);
        assert_eq!(doc.sub.parameters[3].value, ParameterValue::from("Width * 2"));
        assert!(state.value_edits["Note"].error.is_none());
        // A type change goes through the same path as the Type dropdown.
        assert_eq!(retype_parameter(&mut doc.sub, "Hand", |p| p.retyped(ParamType::YesNo)), Ok(()));
        assert_eq!(doc.sub.parameters[4].value, ParameterValue::Bool(false));
        // A change that would break the piece is refused and undone.
        doc.sub.set_condition("P1", Some("CurbType = Rolled")).unwrap();
        let e = retype_parameter(&mut doc.sub, "CurbType", |p| p.retyped(ParamType::Number)).unwrap_err();
        assert!(e.contains("Cannot change"), "{e}");
        assert_eq!(doc.sub.parameters[2].kind, ParamType::Choice);
    }

    #[test]
    fn a_parameter_value_box_takes_an_expression_and_keeps_a_bad_one_out() {
        let (_dir, mut app) = app();
        let mut state = AssignState::default();
        // Start the box empty, so the typed text does not depend on where
        // the cursor would sit in the stored "3.5".
        state.value_edits.insert(
            "Width".to_owned(),
            ValueEdit { text: String::new(), stored: ParameterValue::Number(3.5), error: None },
        );
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(360.0, 900.0));
        let run = |events: Vec<egui::Event>, doc: &mut OpenDoc, state: &mut AssignState| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut outcome = None;
            let mut output = ctx.run_ui(input, |ui| parameters_section(ui, doc, state, &mut outcome));
            output.textures_delta.clear();
        };
        let doc = app.open.as_mut().expect("a file is open");
        run(Vec::new(), doc, &mut state);
        ctx.memory_mut(|memory| memory.request_focus(parameter_value_box("Width")));
        // An expression: it reads, goes into the file, and the bones move.
        run(vec![egui::Event::Text("3.5*2".to_owned())], doc, &mut state);
        assert_eq!(doc.sub.parameters[0].value, ParameterValue::Expression("3.5*2".to_owned()));
        let (x, _) = doc.bones.as_ref().expect("the bones place").get("P1").unwrap();
        assert!((x - 7.0).abs() < 1e-9, "Width is 7 now: {x}");
        assert!(state.value_edits["Width"].error.is_none());
        // A bad expression: the box keeps it with the reason; the file and
        // the bones keep the last value.
        run(vec![egui::Event::Text("W".to_owned())], doc, &mut state);
        assert_eq!(state.value_edits["Width"].text, "3.5*2W");
        let error = state.value_edits["Width"].error.clone().expect("the text does not read");
        assert!(error.contains("has more after position"), "{error}");
        assert_eq!(doc.sub.parameters[0].value, ParameterValue::Expression("3.5*2".to_owned()));
        let (x, _) = doc.bones.as_ref().unwrap().get("P1").unwrap();
        assert!((x - 7.0).abs() < 1e-9, "the last value stays: {x}");
        // The file's value changing under the box (an undo, say) puts its
        // own text back.
        doc.sub.parameters[0].value = ParameterValue::Number(4.0);
        run(Vec::new(), doc, &mut state);
        assert_eq!(state.value_edits["Width"].text, "4");
        assert!(state.value_edits["Width"].error.is_none());
    }

    #[test]
    fn renaming_a_named_number_follows_rule_uses_and_keeps_the_sign() {
        let mut sub = lane();
        sub.points.push(point("P2", RuleTemplate::DeltaXY { dx: ParamValue::Name("-Width".to_owned()), dy: number(0.0) }));
        rename_parameter(&mut sub, "Width", "Half").unwrap();
        assert_eq!(sub.parameters[0].name, "Half");
        assert_eq!(
            sub.points[0].rule,
            RuleTemplate::WidthSlope { width: ParamValue::Name("Half".to_owned()), slope: number(-2.0) }
        );
        let RuleTemplate::DeltaXY { dx, .. } = &sub.points[1].rule else { panic!("P2 keeps its rule") };
        assert_eq!(dx, &ParamValue::Name("-Half".to_owned()), "the sign follows the rename");
        // A name already here, and a name that does not read, are refused
        // and change nothing.
        add_parameter(&mut sub, "Pave").unwrap();
        assert!(rename_parameter(&mut sub, "Half", "Pave").is_err());
        assert!(rename_parameter(&mut sub, "Half", "3").is_err());
        assert!(rename_parameter(&mut sub, "Half", "not").is_err(), "a logic word is no name");
        assert_eq!(sub.parameters[0].name, "Half");
        assert_eq!(sub.points[0].rule, RuleTemplate::WidthSlope { width: ParamValue::Name("Half".to_owned()), slope: number(-2.0) });
    }

    #[test]
    fn renaming_a_named_number_follows_expressions_and_refuses_an_unwritable_name() {
        let mut sub = lane();
        sub.parameters.push(Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/2".to_owned())));
        sub.parameters.push(Parameter::new("width".to_owned(), ParameterValue::Number(9.0)));
        rename_parameter(&mut sub, "Width", "Pave").unwrap();
        let value = |sub: &Subassembly, name: &str| {
            sub.parameters.iter().find(|parameter| parameter.name == name).map(|parameter| parameter.value.clone())
        };
        assert_eq!(value(&sub, "Pave"), Some(ParameterValue::Number(3.5)));
        assert_eq!(value(&sub, "Half"), Some(ParameterValue::Expression("Pave/2".to_owned())), "the expression follows");
        assert_eq!(value(&sub, "width"), Some(ParameterValue::Number(9.0)), "another case is another name");
        assert_eq!(
            sub.points[0].rule,
            RuleTemplate::WidthSlope { width: ParamValue::Name("Pave".to_owned()), slope: number(-2.0) },
            "the rule follows too"
        );
        // A new name the expression reader cannot spell is refused while an
        // expression names the old one: nothing changes.
        let error = rename_parameter(&mut sub, "Pave", "Half.Width").unwrap_err();
        assert!(error.contains("'Half'") && error.contains("expression"), "{error}");
        assert_eq!(value(&sub, "Pave"), Some(ParameterValue::Number(3.5)));
        assert_eq!(value(&sub, "Half"), Some(ParameterValue::Expression("Pave/2".to_owned())));
        // With no expression using it, such a name is fine (a rule can still
        // name it).
        rename_parameter(&mut sub, "width", "width.x").unwrap();
        assert_eq!(value(&sub, "width.x"), Some(ParameterValue::Number(9.0)));
    }

    #[test]
    fn deleting_a_named_number_in_use_is_refused_and_names_the_users() {
        let mut sub = lane();
        sub.parameters.push(Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/2".to_owned())));
        // The point's rule and the other parameter's expression are both
        // named.
        let error = delete_parameter(&mut sub, "Width").unwrap_err();
        assert!(error.contains("point 'P1'"), "the refusal names the point: {error}");
        assert!(error.contains("Subassembly Parameter 'Half'"), "and the expression's user: {error}");
        assert_eq!(sub.parameters.len(), 2, "the used one stays");
        // With the rule no longer using it, the expression alone still
        // refuses, naming only its user.
        sub.points[0].rule = RuleTemplate::WidthSlope { width: number(1.0), slope: number(-2.0) };
        let error = delete_parameter(&mut sub, "Width").unwrap_err();
        assert!(error.contains("'Half'") && !error.contains("point"), "{error}");
        // An unused one goes.
        add_parameter(&mut sub, "Spare").unwrap();
        delete_parameter(&mut sub, "Spare").unwrap();
        assert!(sub.parameters.iter().all(|parameter| parameter.name != "Spare"));
        assert!(delete_parameter(&mut sub, "Gone").is_err());
    }

    #[test]
    fn targets_are_added_renamed_and_deleted_and_a_use_is_named() {
        let mut sub = lane();
        sub.points[0].target = Some("Edge".to_owned());
        sub.points[0].elevation_target = Some("Road".to_owned());
        // A rename follows both slots.
        rename_target(&mut sub, "Edge", "EOP").unwrap();
        rename_target(&mut sub, "Road", "Grade").unwrap();
        assert_eq!(sub.points[0].target.as_deref(), Some("EOP"));
        assert_eq!(sub.points[0].elevation_target.as_deref(), Some("Grade"));
        // A used one cannot go, and the refusal names the point.
        let error = delete_target(&mut sub, "EOP").unwrap_err();
        assert!(error.contains("'P1'"), "{error}");
        assert!(sub.targets.iter().any(|target| target.name == "EOP"));
        // An unused one goes; an empty or taken name is refused.
        delete_target(&mut sub, "Ground").unwrap();
        assert!(!sub.targets.iter().any(|target| target.name == "Ground"));
        assert!(add_target(&mut sub, "  ", TargetKind::Surface).is_err());
        assert!(add_target(&mut sub, "EOP", TargetKind::Surface).is_err());
        assert!(rename_target(&mut sub, "Grade", "EOP").is_err(), "a taken name is refused");
    }

    /// `lane()` with a second point P2 whose condition is `text`.
    fn lane_when(text: &str) -> Subassembly {
        use civil_engine::subassembly::{Logic, WhenEntry};
        let mut sub = lane();
        sub.points.push(point("P2", RuleTemplate::DeltaXY { dx: number(1.0), dy: number(0.0) }));
        sub.set_logic(Logic::new(vec![WhenEntry { point: "P2".to_owned(), condition: text.to_owned() }]));
        sub
    }

    #[test]
    fn a_target_rename_that_a_condition_would_read_differently_is_refused() {
        // A spelling a condition cannot read.
        let mut sub = lane_when("Edge.OFFSET < 20");
        let error = rename_target(&mut sub, "Edge", "Edge 1").unwrap_err();
        assert!(error.contains("'P2'"), "{error}");
        assert!(sub.targets.iter().any(|t| t.name == "Edge"), "the target keeps its name");
        assert_eq!(sub.logic().unwrap().unwrap().when[0].condition, "Edge.OFFSET < 20");
        // A point's name: the condition would read the point.
        let error = rename_target(&mut sub, "Edge", "P1").unwrap_err();
        assert!(error.contains("point"), "{error}");
        // Unread, any name goes; a readable one is followed.
        rename_target(&mut sub, "Road", "Road 2").unwrap();
        rename_target(&mut sub, "Edge", "EOP").unwrap();
        assert_eq!(sub.logic().unwrap().unwrap().when[0].condition, "EOP.OFFSET < 20");
    }

    #[test]
    fn a_target_sharing_a_points_name_neither_rewrites_nor_blocks_the_points_reads() {
        let mut sub = lane_when("P1.OFFSET < 20");
        sub.targets.push(TargetDef { name: "P1".to_owned(), kind: TargetKind::Offset });
        // The condition reads the point, so the target is not a reader...
        assert!(sub.condition_readers(ConditionName::Target, "P1").is_empty());
        rename_target(&mut sub, "P1", "Other 1").unwrap();
        delete_target(&mut sub, "Other 1").unwrap();
        // ...and the rename left the condition alone.
        assert_eq!(sub.logic().unwrap().unwrap().when[0].condition, "P1.OFFSET < 20");
    }

    #[test]
    fn a_parameter_cannot_take_a_side_word_while_a_condition_reads_it() {
        let mut sub = lane_when("Width > 2");
        for word in ["side", "left", "right"] {
            let error = rename_parameter(&mut sub, "Width", word).unwrap_err();
            assert!(error.contains("side"), "{error}");
        }
        assert_eq!(sub.parameters[0].name, "Width");
        rename_parameter(&mut sub, "Width", "Half").unwrap();
        assert_eq!(sub.logic().unwrap().unwrap().when[0].condition, "Half > 2");
    }

    #[test]
    fn an_empty_target_add_focuses_the_name_box() {
        let (_dir, mut app) = app();
        let doc = app.open.as_mut().expect("a file is open");
        let before = doc.sub.targets.len();
        let mut state = AssignState::default();
        // Add with nothing typed: nothing is added, and the Add asks for the
        // focus back on the name box.
        let error = add_target_from_row(&mut doc.sub, &mut state, "  ", TargetKind::Offset).unwrap_err();
        assert!(error.contains("Give the target a name"), "{error}");
        assert_eq!(doc.sub.targets.len(), before, "nothing was added");
        assert!(state.focus_new_target, "the empty Add asked for the name box");

        // The row takes the focus on the box's own id, once.
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(320.0, 640.0))),
            ..Default::default()
        };
        let mut outcome = None;
        let mut output = ctx.run_ui(input, |ui| targets_section(ui, doc, &mut state, &mut outcome));
        output.textures_delta.clear();
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(target_name_box()));
        assert!(!state.focus_new_target, "the focus is asked for once");

        // A named Add adds and leaves the focus alone.
        let mut state = AssignState::default();
        add_target_from_row(&mut doc.sub, &mut state, "New edge", TargetKind::Offset).unwrap();
        assert!(!state.focus_new_target);
    }

    #[test]
    fn a_target_kind_change_is_refused_when_a_point_stops_fitting() {
        let mut sub = lane();
        sub.points[0].target = Some("Edge".to_owned());
        sub.points[0].elevation_target = Some("Road".to_owned());
        // A width rule cannot use a surface target.
        let error = set_target_kind(&mut sub, "Edge", TargetKind::Surface).unwrap_err();
        assert!(error.contains("'P1'"), "the refusal names the point: {error}");
        assert_eq!(sub.targets.iter().find(|target| target.name == "Edge").unwrap().kind, TargetKind::Offset);
        // An elevation slot cannot name a non-elevation target.
        let error = set_target_kind(&mut sub, "Road", TargetKind::Offset).unwrap_err();
        assert!(error.contains("'P1'"), "{error}");
        assert_eq!(sub.targets.iter().find(|target| target.name == "Road").unwrap().kind, TargetKind::Elevation);
        // A change the uses still fit is allowed, and an unused target changes freely.
        set_target_kind(&mut sub, "Edge", TargetKind::Elevation).unwrap();
        assert_eq!(sub.targets.iter().find(|target| target.name == "Edge").unwrap().kind, TargetKind::Elevation);
        set_target_kind(&mut sub, "Ground", TargetKind::Offset).unwrap();
        assert_eq!(sub.targets.iter().find(|target| target.name == "Ground").unwrap().kind, TargetKind::Offset);
    }

    #[test]
    fn a_target_pick_is_applied_or_marked_and_blocks_save() {
        let (_dir, mut app) = app();
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        // A width rule takes an offset target: it goes into the file and the
        // bones stay placed.
        edit_target(&mut app, |draft| draft.targets.target = Some("Edge".to_owned()));
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].target.as_deref(), Some("Edge"));
        assert!(app.open.as_ref().unwrap().bones.is_ok());
        assert!(draft_point(&app).targets.error.is_none());
        assert!(app.edit_problem().is_none());
        // A surface target does not fit: the file keeps the last assignment,
        // the draft keeps the pick with the engine's reason, and Save is
        // blocked as it is for a rule value that does not read.
        edit_target(&mut app, |draft| draft.targets.target = Some("Ground".to_owned()));
        assert_eq!(
            app.open.as_ref().unwrap().sub.points[0].target.as_deref(),
            Some("Edge"),
            "the last assignment stays"
        );
        let error = draft_point(&app).targets.error.clone().expect("the pick is refused");
        assert!(error.contains("surface target"), "{error}");
        assert!(app.edit_problem().is_some_and(|problem| problem.starts_with("Target: ")));
        assert!(!app.request_save(), "the blocked Save does not go ahead");
        assert!(app.status.as_ref().unwrap().text.starts_with("Save is blocked"), "{:?}", app.status);
        // Picking one that fits clears the error and applies.
        edit_target(&mut app, |draft| draft.targets.target = Some("Road".to_owned()));
        assert!(draft_point(&app).targets.error.is_none());
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].target.as_deref(), Some("Road"));
        assert!(app.edit_problem().is_none());
    }

    #[test]
    fn a_target_kind_change_rechecks_a_refused_pick_and_applies_it() {
        let (_dir, mut app) = app();
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        // A surface target does not fit a width rule: the pick is marked and
        // Save is blocked.
        edit_target(&mut app, |draft| draft.targets.target = Some("Ground".to_owned()));
        assert!(draft_point(&app).targets.error.is_some());
        assert!(app.edit_problem().is_some());
        // Ground becomes an offset target, which the rule takes. The draft is
        // checked again as the Assign panel does after a kind change: the
        // pick applies and Save is no longer blocked.
        set_target_kind(&mut app.open.as_mut().unwrap().sub, "Ground", TargetKind::Offset).unwrap();
        app.assign_done(Done::TargetKindChanged { name: "Ground".to_owned(), kind: TargetKind::Offset });
        assert!(draft_point(&app).targets.error.is_none());
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].target.as_deref(), Some("Ground"));
        assert!(app.edit_problem().is_none());
        assert!(app.status.as_ref().is_some_and(|status| status.text.contains("now Offset")));
    }

    #[test]
    fn a_kind_change_that_still_does_not_fit_keeps_the_reason() {
        let (_dir, mut app) = app();
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        edit_target(&mut app, |draft| draft.targets.target = Some("Ground".to_owned()));
        let before = draft_point(&app).targets.error.clone().expect("the pick is refused");
        // Ground stays a surface target: the re-check keeps the engine's
        // reason and the file keeps its last (empty) assignment.
        app.assign_done(Done::TargetKindChanged { name: "Ground".to_owned(), kind: TargetKind::Surface });
        assert_eq!(draft_point(&app).targets.error.clone(), Some(before));
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].target, None);
    }

    #[test]
    fn clearing_renames_closes_both_boxes() {
        let mut state = AssignState::default();
        state.open_renames();
        assert!(state.renaming());
        state.clear_renames();
        assert!(!state.renaming());
        assert!(state.rename_parameter.is_none());
        assert!(state.rename_target.is_none());
    }

    #[test]
    fn renames_follow_the_selection_drafts_text_and_pick() {
        let (_dir, mut app) = app();
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        // The rule field is typed as a signed reference and follows.
        {
            let Some(Draft::Point(mut draft)) = app.edit.take() else { panic!("no point draft") };
            draft.values[0] = " -Width ".to_owned();
            app.edit = Some(Draft::Point(draft));
        }
        app.follow_parameter_rename("Width", "W");
        assert_eq!(draft_point(&app).values[0], " -W ", "the sign and the spacing stay");
        // The picked target follows a target rename.
        edit_target(&mut app, |draft| draft.targets.target = Some("Edge".to_owned()));
        app.follow_target_rename("Edge", "EOP");
        assert_eq!(draft_point(&app).targets.target.as_deref(), Some("EOP"));
    }

    fn lane_with_condition() -> Subassembly {
        use civil_engine::subassembly::{Logic, WhenEntry};
        let mut sub = lane();
        sub.points.push(point("P2", RuleTemplate::WidthSlope { width: number(1.0), slope: number(0.0) }));
        sub.points[1].from = Some("P1".to_owned());
        sub.points[0].target = Some("Edge".to_owned());
        sub.set_logic(Logic::new(vec![WhenEntry { point: "P2".into(), condition: "Width > 3 and Edge.OFFSET < 20".into() }]));
        sub
    }

    #[test]
    fn a_parameter_or_target_rename_follows_the_conditions_and_a_delete_is_refused() {
        let mut sub = lane_with_condition();
        let error = delete_parameter(&mut sub, "Width").expect_err("a condition reads Width");
        assert!(error.contains("condition of point 'P2'"), "{error}");
        let error = delete_target(&mut sub, "Edge").expect_err("a rule and a condition use Edge");
        assert!(error.contains("Edge"), "{error}");
        rename_parameter(&mut sub, "Width", "Wide").unwrap();
        rename_target(&mut sub, "Edge", "Kerb").unwrap();
        assert_eq!(sub.logic().unwrap().unwrap().when[0].condition, "Wide > 3 and Kerb.OFFSET < 20");
        sub.resolve().expect("the renamed piece still resolves");
        // A parameter name the condition reader cannot spell is refused.
        let error = rename_parameter(&mut sub, "Wide", "Wide.x").expect_err("not readable");
        assert!(error.contains("condition"), "{error}");
        assert!(sub.parameters.iter().any(|p| p.name == "Wide"), "nothing changed");
    }
}
