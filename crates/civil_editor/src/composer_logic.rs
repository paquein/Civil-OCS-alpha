// SPDX-License-Identifier: GPL-3.0-only
//! The Properties window's "Placed only when" editor, the live check and
//! the Superelevation / Shoulder ticks (composer tool audit, item 4).
//!
//! The condition is the engine's: a text in the file's `logic` block, read
//! by the corridor's condition reader. Here it shows as rows (`left op
//! right`, joined by and / or) when it is that simple
//! ([`condition_rows`]), and always as its raw text, which edits anything
//! the reader takes. Each edit is checked by the engine
//! ([`Subassembly::set_condition`]); a refused one stays in the draft with
//! its reason and blocks Save, like a rule value.
//!
//! The live check places the piece as the live test does (its ground,
//! cross slope and dragged targets) with a "Preview as" side and target
//! state on top, and works each condition out with the corridor's own
//! [`Condition::evaluate`]. The canvas dims the points and links that
//! placement leaves out. Nothing here is saved.
//!
//! This is a child of `composer`, like `composer_test.rs`.

use std::collections::{HashMap, HashSet};

use civil_engine::corridor::{ConditionInputs, SectionSlopes, Side};
use civil_engine::subassembly::{condition_rows, condition_text, CmpOp, ConditionRow, Join, PCodeLibrary, ReadingKind, Subassembly, TargetKind};
use eframe::egui::{self, RichText};

use super::live::LiveInputs;
use crate::control::{self, Kind, Named as _};
use crate::theme;

/// The raw text field's place in the draft's undo marks: typing on in it
/// stays one Undo step. Row operands follow it (two per row).
pub(super) const TEXT_FIELD: usize = 1000;

/// The point's condition as the Properties window has it: the text as
/// typed, and why the engine refused it, if it did.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct ConditionDraft {
    pub text: String,
    pub error: Option<String>,
    /// Changed since it was last put on the file.
    pub dirty: bool,
}

impl ConditionDraft {
    pub fn of(sub: &Subassembly, point: &str) -> Self {
        Self { text: sub.condition_of(point).unwrap_or_default(), error: None, dirty: false }
    }

    /// Put the draft on the file; a refused condition leaves the file as
    /// it was and keeps the reason.
    pub fn apply(&mut self, sub: &mut Subassembly, point: &str) {
        if !self.dirty {
            return;
        }
        let text = self.text.trim();
        match sub.set_condition(point, (!text.is_empty()).then_some(text)) {
            Ok(()) => {
                self.error = None;
                self.dirty = false;
            }
            Err(error) => self.error = Some(error.0),
        }
    }
}

/// What the canvas and the live check preview the piece as, on top of the
/// live test's values: the side (`None`: the piece's own) and whether the
/// offset targets are found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PreviewAs {
    pub side: Option<Side>,
    pub targets_found: bool,
}

impl Default for PreviewAs {
    fn default() -> Self {
        Self { side: None, targets_found: true }
    }
}

/// The piece placed for the preview: which file points it leaves out, and
/// each condition's answer (`Err`: why it cannot be worked out).
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct LogicPreview {
    pub unplaced: HashSet<String>,
    pub answers: HashMap<String, Result<bool, String>>,
}

impl LogicPreview {
    /// The points a condition leaves out of this preview, in the file's
    /// order, each with why: its condition is false, its condition cannot
    /// be worked out (with the engine's reason), or its start is one of
    /// those. Nothing a condition drops goes unsaid (user-choices, PKT
    /// conditions 4). A point left out for another reason (no ground for a
    /// daylight, a cut/fill mark) is not listed here.
    pub fn left_out_by_conditions(&self, sub: &Subassembly) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for p in sub.points.iter().filter(|p| self.unplaced.contains(&p.name)) {
            let why = match self.answers.get(&p.name) {
                Some(Ok(false)) => Some("its condition is false".to_owned()),
                Some(Err(why)) => Some(format!("its condition cannot be worked out: {why}")),
                _ => p.from.as_deref().filter(|from| out.iter().any(|(name, _)| name == from)).map(|from| format!("it starts from {from}")),
            };
            if let Some(why) = why {
                out.push((p.name.clone(), why));
            }
        }
        out
    }

    /// [`Self::left_out_by_conditions`] as one line for the canvas, or
    /// `None` when every conditional point is placed.
    pub fn unplaced_line(&self, sub: &Subassembly) -> Option<String> {
        let out = self.left_out_by_conditions(sub);
        if out.is_empty() {
            return None;
        }
        let listed: Vec<String> = out.iter().map(|(name, why)| format!("{name} ({why})")).collect();
        Some(format!("Unplaced in this preview: {}", listed.join("; ")))
    }
}

/// Place `sub` as the corridor would with the live test's values and
/// `preview`, and work its conditions out. A piece the engine refuses is
/// an `Err` with its words.
pub(super) fn logic_preview(sub: &Subassembly, codes: &PCodeLibrary, inputs: &LiveInputs, preview: PreviewAs) -> Result<LogicPreview, String> {
    let mut sub = sub.clone();
    let flipped = preview.side.is_some_and(|side| side != sub.side);
    if let Some(side) = preview.side {
        sub.side = side;
    }
    let assembly = sub.resolve_with(codes).map_err(|error| error.to_string())?;
    let component = assembly.components.first().ok_or_else(|| "The subassembly has no component".to_owned())?;
    if component.points.len() != sub.points.len() {
        return Err("The resolved points do not match the file's points".to_owned());
    }
    let placed_name = |i: usize| component.points[i].name.clone();
    let (level, slope) = (inputs.ground_level, inputs.ground_slope / 100.0);
    let ground = move |x: f64| Some(level + slope * x);
    let ground_ref: Option<&dyn Fn(f64) -> Option<f64>> = if inputs.ground_on { Some(&ground) } else { None };
    let slopes = inputs.super_on.then_some(SectionSlopes { left: inputs.cross_slope, right: inputs.cross_slope, rollover: None });
    // A surface slot finds the live test's ground when targets are found,
    // so `Slot.FOUND` reads it; the point is placed on that same ground.
    let mut grounds: HashMap<String, &dyn Fn(f64) -> Option<f64>> = HashMap::new();

    let mut offsets: HashMap<String, f64> = HashMap::new();
    let mut heights: HashMap<String, f64> = HashMap::new();
    if preview.targets_found {
        // An offset target not dragged in the live test is found where the
        // point sits in the bones (outwards positive, mirrored on the left).
        // Not a placement: a condition that reads the target would leave
        // the point out of that, before it had an offset to give.
        let bones = sub.bones().map_err(|error| error.to_string())?;
        let outwards = if sub.side == Side::Left { -1.0 } else { 1.0 };
        let designed = |name: &str| bones.get(name).map(|(x, y)| (outwards * x, y));
        let kind = |slot: &str| sub.targets.iter().find(|t| t.name == slot).map(|t| t.kind);
        for (i, p) in sub.points.iter().enumerate() {
            if let Some(slot) = p.target.as_deref().filter(|slot| kind(slot) == Some(TargetKind::Offset)) {
                let dragged = inputs.offsets.get(slot).map(|v| if flipped { -v } else { *v });
                if let Some(value) = dragged.or_else(|| designed(&p.name).map(|(x, _)| x)) {
                    offsets.insert(placed_name(i), value);
                }
            }
            if let (Some(g), true) = (ground_ref, p.target.as_deref().is_some_and(|slot| kind(slot) == Some(TargetKind::Surface))) {
                grounds.insert(placed_name(i), g);
            }
            let height_slot = p.elevation_target.as_deref().or(p.target.as_deref().filter(|slot| kind(slot) == Some(TargetKind::Elevation)));
            if let Some(value) = height_slot.and_then(|slot| inputs.heights.get(slot)) {
                heights.insert(placed_name(i), *value);
            }
        }
    }
    let placed = assembly.place_section_on(ground_ref, &grounds, &offsets, &heights, slopes).map_err(|error| error.to_string())?;

    let mut out = LogicPreview::default();
    let point_at = |name: &str| placed.get(name);
    let ground_at = |_: &str, x: f64| ground_ref.and_then(|g| g(x));
    let target_offset = |name: &str| offsets.get(name).copied();
    let target_found = |name: &str, kind: TargetKind| match kind {
        TargetKind::Offset => offsets.contains_key(name),
        TargetKind::Elevation => heights.contains_key(name),
        TargetKind::Surface => grounds.contains_key(name),
    };
    let reading = ConditionInputs {
        point_at: &point_at,
        ground_at: &ground_at,
        target_offset: &target_offset,
        target_found: &target_found,
        superelevation: component.super_readings(slopes),
    };
    for (i, p) in sub.points.iter().enumerate() {
        if placed.get(&placed_name(i)).is_none() {
            out.unplaced.insert(p.name.clone());
        }
        if let Some(when) = &component.points[i].when {
            out.answers.insert(p.name.clone(), when.evaluate_at(sub.side, &reading));
        }
    }
    Ok(out)
}

/// What the condition editor did this frame.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ConditionEdit {
    pub changed: bool,
    /// The text field typed into, when typing is all that happened.
    pub typing: Option<usize>,
}

/// The "Placed only when" editor for `point`: always / only when, the rows
/// when the text is that simple, the raw text, the engine's refusal, and
/// the live answer.
pub(super) fn condition_editor(
    ui: &mut egui::Ui,
    draft: &mut ConditionDraft,
    sub: &Subassembly,
    point: &str,
    preview: Option<&Result<LogicPreview, String>>,
) -> ConditionEdit {
    let mut edit = ConditionEdit::default();
    let on = !draft.text.trim().is_empty();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Placed").size(theme::font::SMALL).color(theme::TEXT_DIM));
        let shown = if on { "only when" } else { "always" };
        let combo = egui::ComboBox::from_id_salt("composer-point-placed")
            .selected_text(shown)
            .width(126.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(!on, "always").named("Placed: always").clicked() && on {
                    draft.text.clear();
                    edit.changed = true;
                }
                if ui.selectable_label(on, "only when").named("Placed: only when").clicked() && !on {
                    draft.text = starter_condition(sub);
                    edit.changed = true;
                }
            });
        let response = combo.response.on_hover_text(
            "Always, or only where a condition holds at the section. A point left out takes its links, shapes and the points started from it out too.",
        );
        control::seen_value(response, "Point placed", Kind::Button, || shown.to_owned());
    });
    if draft.text.trim().is_empty() && !edit.changed {
        return edit;
    }

    let readings = sub.condition_readings(point);
    match condition_rows(&draft.text) {
        Some(mut rows) => {
            let mut rows_changed = false;
            let mut remove = None;
            for (i, row) in rows.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if i == 0 {
                        ui.label(RichText::new("when").size(theme::font::SMALL).color(theme::TEXT_DIM));
                    } else {
                        let combo = egui::ComboBox::from_id_salt(("composer-condition-join", i))
                            .selected_text(row.join.word())
                            .width(44.0)
                            .show_ui(ui, |ui| {
                                for join in [Join::And, Join::Or] {
                                    if ui.selectable_label(row.join == join, join.word()).named(&format!("Condition row {} join: {}", i + 1, join.word())).clicked() && row.join != join {
                                        row.join = join;
                                        rows_changed = true;
                                    }
                                }
                            });
                        combo.response.on_hover_text("'and' joins before 'or': a and b or c is (a and b) or c");
                    }
                    if operand(ui, &mut row.left, ("left", i), &readings, None) {
                        rows_changed = true;
                        edit.typing = Some(TEXT_FIELD + 1 + 2 * i);
                    }
                    let combo = egui::ComboBox::from_id_salt(("composer-condition-op", i))
                        .selected_text(row.op.label())
                        .width(34.0)
                        .show_ui(ui, |ui| {
                            for op in CmpOp::ALL {
                                if ui.selectable_label(row.op == op, op.label()).named(&format!("Condition row {} op: {}", i + 1, op.symbol())).clicked() && row.op != op {
                                    row.op = op;
                                    rows_changed = true;
                                }
                            }
                        });
                    control::seen_value(combo.response, &format!("Condition row {} op", i + 1), Kind::Button, || row.op.symbol().to_owned());
                    // The words the left side compares with: the side's, or a
                    // typed parameter's (a Choice's list, true/false, left/right/none).
                    let left = row.left.trim();
                    let words: Vec<String> = if left == "side" {
                        vec!["left".to_owned(), "right".to_owned()]
                    } else if left.rsplit_once('.').is_some_and(|(_, attr)| attr.eq_ignore_ascii_case("FOUND")) {
                        vec!["true".to_owned(), "false".to_owned()]
                    } else {
                        sub.parameters.iter().find(|p| p.name == left).map(|p| p.condition_words()).unwrap_or_default()
                    };
                    if operand(ui, &mut row.right, ("right", i), &readings, Some(&words)) {
                        rows_changed = true;
                        edit.typing = Some(TEXT_FIELD + 2 + 2 * i);
                    }
                    if ui.small_button("\u{00D7}").on_hover_text("Remove this comparison").named(&format!("Condition row {} remove", i + 1)).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                rows.remove(i);
                rows_changed = true;
                edit.typing = None;
            }
            ui.horizontal(|ui| {
                for join in [Join::And, Join::Or] {
                    let label = format!("+ {}", join.word());
                    if ui.small_button(&label).on_hover_text("Add a comparison").named(&format!("Condition add {}", join.word())).clicked() {
                        rows.push(ConditionRow { join, left: "side".to_owned(), op: CmpOp::Eq, right: side_word(sub.side).to_owned() });
                        rows_changed = true;
                        edit.typing = None;
                    }
                }
            });
            if rows_changed {
                let typing = edit.typing;
                draft.text = condition_text(&rows);
                edit.changed = true;
                edit.typing = typing;
            }
        }
        None => {
            ui.label(
                RichText::new("This condition is more than rows show (not, brackets around and/or): edit its text.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
        }
    }

    ui.horizontal(|ui| {
        ui.label(RichText::new("Text").size(theme::font::SMALL).color(theme::TEXT_DIM));
        let response = ui
            .add(egui::TextEdit::singleline(&mut draft.text).id_salt("composer-condition-text").desired_width(170.0).font(egui::TextStyle::Monospace))
            .on_hover_text(
                "The condition as the file keeps it: comparisons (= != < <= > >=) joined by and, or, not, over numbers, + - * / ( ) abs min max if, parameters, Pn.Y, Pn.OFFSET, Pn.CUT, Pn.FILL of earlier points, Target.OFFSET, Target.FOUND = true / false, SE.LANE and SE.SHOULDER (superelevation %, 0 with none), and side = left / right.",
            );
        if response.changed() {
            edit.changed = true;
            edit.typing = Some(TEXT_FIELD);
        }
        control::seen_value(response, "Condition text", Kind::Field, || draft.text.clone());
    });
    if let Some(error) = &draft.error {
        ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
    }
    if !edit.changed {
        if let Some(line) = answer_line(point, preview) {
            ui.label(line);
        }
    }
    edit
}

/// The condition a new "only when" starts with: the piece's own side, true
/// as it is drawn.
fn starter_condition(sub: &Subassembly) -> String {
    format!("side = {}", side_word(sub.side))
}

fn side_word(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
    }
}

/// One operand: typed, or picked from what the point's condition can read.
/// `side_words`: the right-hand side, with `left` / `right` offered first
/// when the left reads `side`. True when the text changed.
fn operand(ui: &mut egui::Ui, value: &mut String, id: (&str, usize), readings: &[civil_engine::subassembly::ConditionReading], words: Option<&[String]>) -> bool {
    let name = format!("Condition row {} {}", id.1 + 1, id.0);
    let response = ui
        .add(egui::TextEdit::singleline(value).id_salt(("composer-condition", id.0, id.1)).desired_width(72.0))
        .on_hover_text("A number, a parameter, a reading (P1.Y, P1.CUT, Edge.OFFSET, Edge.FOUND, SE.LANE, side) or an expression over them");
    let mut changed = response.changed();
    control::seen_value(response, &name, Kind::Field, || value.clone());
    let menu = ui.menu_button("\u{23f7}", |ui| {
        let mut pick = |ui: &mut egui::Ui, text: &str, what: &str| {
            if ui.button(text).on_hover_text(what).named(&format!("{name}: {text}")).clicked() {
                if value != text {
                    *value = text.to_owned();
                    changed = true;
                }
                ui.close();
            }
        };
        if let Some(words) = words.filter(|w| !w.is_empty()) {
            for word in words {
                pick(ui, word, "A value to compare with");
            }
            ui.separator();
        }
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            let mut last = None;
            for reading in readings {
                // The right-hand side compares with a value: `side` is read
                // on the left.
                if words.is_some() && reading.kind == ReadingKind::Side {
                    continue;
                }
                if last.is_some_and(|k| k != reading.kind) {
                    ui.separator();
                }
                last = Some(reading.kind);
                pick(ui, &reading.text, &reading.what);
            }
        });
    });
    menu.response.on_hover_text("Pick what to read: only points before this one are offered (a point is placed in table order)").named(&format!("{name} pick"));
    changed
}

/// The live answer under the condition, with the preview's values.
fn answer_line(point: &str, preview: Option<&Result<LogicPreview, String>>) -> Option<RichText> {
    let preview = match preview? {
        Ok(preview) => preview,
        Err(error) => return Some(RichText::new(format!("Now: cannot place the piece ({error})")).size(theme::font::TINY).color(theme::WARNING)),
    };
    let left_out = preview.unplaced.contains(point);
    let (text, color) = match preview.answers.get(point)? {
        Ok(true) if left_out => ("Now: true, but the point is left out (its start, or a cut/fill mark)".to_owned(), theme::WARNING),
        Ok(true) => ("Now: true: placed".to_owned(), theme::PRIMARY),
        Ok(false) => ("Now: false: left out".to_owned(), theme::TEXT_DIM),
        Err(why) => (format!("Now: cannot tell ({why}): left out"), theme::WARNING),
    };
    Some(RichText::new(text).size(theme::font::TINY).color(color))
}

/// The small "Preview as" control: the side and whether targets are found.
/// True when it changed.
pub(super) fn preview_as(ui: &mut egui::Ui, preview: &mut PreviewAs, own: Side) -> bool {
    let before = *preview;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Preview as").size(theme::font::SMALL).color(theme::TEXT_DIM)).on_hover_text(
            "Only the canvas and the Now line follow this, with the live test's ground, cross slope and targets; nothing is saved",
        );
        let side = preview.side.unwrap_or(own);
        let combo = egui::ComboBox::from_id_salt("composer-preview-side").selected_text(side_word(side)).width(54.0).show_ui(ui, |ui| {
            for s in [Side::Left, Side::Right] {
                if ui.selectable_label(side == s, side_word(s)).named(&format!("Preview side: {}", side_word(s))).clicked() {
                    preview.side = (s != own).then_some(s);
                }
            }
        });
        control::seen_value(combo.response, "Preview side", Kind::Button, || side_word(side).to_owned());
        let found = if preview.targets_found { "targets found" } else { "no targets" };
        let combo = egui::ComboBox::from_id_salt("composer-preview-targets").selected_text(found).width(100.0).show_ui(ui, |ui| {
            if ui.selectable_label(preview.targets_found, "targets found").named("Preview targets: found").clicked() {
                preview.targets_found = true;
            }
            if ui.selectable_label(!preview.targets_found, "no targets").named("Preview targets: not found").clicked() {
                preview.targets_found = false;
            }
        });
        control::seen_value(combo.response, "Preview targets", Kind::Button, || found.to_owned());
    });
    *preview != before
}

/// The Superelevation and Shoulder ticks; true when one changed.
pub(super) fn flag_ticks(ui: &mut egui::Ui, superelevation: &mut bool, shoulder: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let response = ui.checkbox(superelevation, RichText::new("Superelevation").size(theme::font::SMALL)).on_hover_text(
            "A lane: where the corridor's alignment has superelevation, a Delta X and Slope rule takes its side's cross slope instead of its own. Other rules ignore it; an elevation target still wins.",
        );
        changed |= response.changed();
        control::seen_value(response, "Point superelevation", Kind::Button, || superelevation.to_string());
        let response = ui.checkbox(shoulder, RichText::new("Shoulder").size(theme::font::SMALL)).on_hover_text(
            "A shoulder: where there is superelevation, a Delta X and Slope rule rolls over. On the high side it keeps its slope unless that differs from the lane's by more than the maximum rollover; on the low side it takes the lane's slope when that is steeper.",
        );
        changed |= response.changed();
        control::seen_value(response, "Point shoulder", Kind::Button, || shoulder.to_string());
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::subassembly::{LinkTemplate, Mark, ParamValue, PointTemplate, RuleTemplate, TargetDef};

    fn point(name: &str, from: Option<&str>, dx: f64, dy: f64) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: Vec::new(),
            line_by_name: false,
            from: from.map(str::to_owned),
            rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(dy) },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        }
    }

    /// P1 3.5 out, P2 a drop below it placed only on the right, P3 from P2
    /// following the offset target Edge, placed only where Edge is found.
    fn sided() -> Subassembly {
        let mut p3 = point("P3", Some("P2"), 1.0, 0.0);
        p3.target = Some("Edge".to_owned());
        let mut sub = Subassembly {
            version: civil_engine::subassembly::VERSION,
            name: "Sided".to_owned(),
            side: Side::Right,
            parameters: Vec::new(),
            targets: vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }],
            geometry: Vec::new(),
            points: vec![point("P1", None, 3.5, 0.0), point("P2", Some("P1"), 0.0, -0.2), p3],
            links: vec![
                LinkTemplate { rme: Vec::new(), from: "P1".into(), to: "P2".into(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
                LinkTemplate { rme: Vec::new(), from: "P2".into(), to: "P3".into(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
            ],
            shapes: Vec::new(),
            logic: None,
        };
        sub.set_condition("P2", Some("side = right")).unwrap();
        sub.set_condition("P3", Some("Edge.OFFSET > 0")).unwrap();
        sub
    }

    #[test]
    fn the_preview_follows_the_side_and_the_targets() {
        let sub = sided();
        let codes = PCodeLibrary::default();
        let inputs = LiveInputs::default();
        let own = logic_preview(&sub, &codes, &inputs, PreviewAs::default()).unwrap();
        assert!(own.unplaced.is_empty(), "{own:?}");
        assert_eq!(own.answers.get("P2"), Some(&Ok(true)));
        // On the left, P2's condition fails, and P3 started from it goes too.
        let left = logic_preview(&sub, &codes, &inputs, PreviewAs { side: Some(Side::Left), targets_found: true }).unwrap();
        assert_eq!(left.answers.get("P2"), Some(&Ok(false)));
        assert_eq!(left.unplaced, HashSet::from(["P2".to_owned(), "P3".to_owned()]));
        // With no targets, Edge.OFFSET cannot be read: P3 is left out, and
        // the reason says why.
        let none = logic_preview(&sub, &codes, &inputs, PreviewAs { side: None, targets_found: false }).unwrap();
        assert_eq!(none.unplaced, HashSet::from(["P3".to_owned()]));
        let why = none.answers.get("P3").unwrap().clone().unwrap_err();
        assert!(why.contains("target 'Edge' is not found"), "{why}");
    }

    /// Night job 5 (PKT conditions 4): the canvas says which points the
    /// preview leaves out and why; nothing is dropped without a word.
    #[test]
    fn the_preview_names_every_point_a_condition_leaves_out_with_the_reason() {
        let sub = sided();
        let codes = PCodeLibrary::default();
        let inputs = LiveInputs::default();
        let own = logic_preview(&sub, &codes, &inputs, PreviewAs::default()).unwrap();
        assert_eq!(own.unplaced_line(&sub), None, "everything is placed: nothing to say");
        let left = logic_preview(&sub, &codes, &inputs, PreviewAs { side: Some(Side::Left), targets_found: true }).unwrap();
        let out = left.left_out_by_conditions(&sub);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0], ("P2".to_owned(), "its condition is false".to_owned()));
        assert_eq!(out[1].0, "P3");
        assert!(out[1].1 == "it starts from P2" || out[1].1 == "its condition is false", "{out:?}");
        let none = logic_preview(&sub, &codes, &inputs, PreviewAs { side: None, targets_found: false }).unwrap();
        let line = none.unplaced_line(&sub).unwrap();
        assert!(line.starts_with("Unplaced in this preview: P3 (its condition cannot be worked out: "), "{line}");
        assert!(line.contains("target 'Edge' is not found"), "{line}");
    }

    #[test]
    fn the_preview_reads_found_and_superelevation() {
        let mut sub = sided();
        sub.set_condition("P3", Some("Edge.FOUND = true and SE.LANE = 0")).unwrap();
        let codes = PCodeLibrary::default();
        let mut inputs = LiveInputs::default();
        let found = logic_preview(&sub, &codes, &inputs, PreviewAs { side: None, targets_found: true }).unwrap();
        assert_eq!(found.answers.get("P3"), Some(&Ok(true)));
        // Not found reads false (an answer, not "cannot tell").
        let none = logic_preview(&sub, &codes, &inputs, PreviewAs { side: None, targets_found: false }).unwrap();
        assert_eq!(none.answers.get("P3"), Some(&Ok(false)));
        // With the live test's superelevation on, SE.LANE is its cross slope.
        inputs.super_on = true;
        inputs.cross_slope = 4.0;
        let tilted = logic_preview(&sub, &codes, &inputs, PreviewAs { side: None, targets_found: true }).unwrap();
        assert_eq!(tilted.answers.get("P3"), Some(&Ok(false)));
    }

    #[test]
    fn a_draft_applies_a_good_condition_and_keeps_a_refused_one() {
        let mut sub = sided();
        let mut draft = ConditionDraft::of(&sub, "P2");
        assert_eq!(draft.text, "side = right");
        draft.text = "P3.Y > 0".to_owned();
        draft.dirty = true;
        draft.apply(&mut sub, "P2");
        assert!(draft.error.as_deref().is_some_and(|e| e.contains("only earlier points")), "{draft:?}");
        assert_eq!(sub.condition_of("P2").as_deref(), Some("side = right"), "the file keeps its condition");
        draft.text = "   ".to_owned();
        draft.apply(&mut sub, "P2");
        assert_eq!((draft.error.clone(), draft.dirty, sub.condition_of("P2")), (None, false, None));
    }
}
