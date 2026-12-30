// SPDX-License-Identifier: GPL-3.0-only
//! The rules every Civil-OCS dialog follows (2026-11-24 UX pass, AGREED
//! section 7), as code and not as habit.
//!
//! A command's dialog reaches the host through [`polished`]: every
//! `start_interactive` call wraps its command in it, so the rules that can
//! be applied to a finished [`DialogDef`] are applied to all of them, with
//! no call site left to forget:
//!
//! * a label carries no trailing colon (the host lays a label beside its
//!   field; 485 labels had one and 61 did not);
//! * the title carries no "Civil-OCS: " prefix (rule 1: the title is the
//!   ribbon label);
//! * help text and tick labels name the dialog's own confirm button where
//!   they said "OK" (rule 6).
//! * a note that names another command names its ribbon button instead
//!   (`Run RD_CONFLICTS.` reads `Press Site & Utilities › … › Conflict
//!   Check.`), by the rule the command line's messages follow.
//!
//! The rules that need the author (field order, the confirm button's verb,
//! what goes under Options) are the helpers below and the tests in
//! `dialogs_hunt.rs`.

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, Handle, InteractiveCommand, PreviewWire};
use std::collections::HashMap;

/// `label` without a trailing colon (and the space before or after it).
pub(crate) fn plain_label(label: &str) -> String {
    let t = label.trim_end();
    t.strip_suffix(':').map_or(t, str::trim_end).to_string()
}

/// `text` naming the dialog's own confirm button where it said "OK": the
/// button reads `submit` ("Create", "Pick PIs"…), and a sentence such as
/// "After OK, pick the corner" pointed at a button that is not there.
/// Only the phrases that mean the button are rewritten.
pub(crate) fn name_the_button(text: &str, submit: &str) -> String {
    if submit == "OK" {
        return text.to_string();
    }
    let mut out = text.to_string();
    for lead in ["After ", "after ", "on ", "On ", "press ", "Press "] {
        for tail in [",", " ", ".", ":", ";", ")"] {
            out = out.replace(&format!("{lead}OK{tail}"), &format!("{lead}{submit}{tail}"));
        }
    }
    out
}

/// The question between a dialog and what it does, when its name is an
/// object the project already has (batch 9: `Replaces the existing profile
/// 'x'`, shown only when it would, in place of a standing list of names).
/// It has the dialog's own title, one sentence and a verb. It may only
/// follow a dialog: the host opens none after a pick.
pub(crate) fn confirm(title: &str, question: &str, submit: &str) -> DialogDef {
    DialogDef::new(title).width(440.0).with_control(DialogControl::InfoText { text: question.to_string(), align_h: None }).submit_label(submit)
}

/// Hunt 4: a refusal shown in a dialog (`Not applied: …`) is the typed
/// line's own message, and some end with that line: its usage (`Give the
/// point numbers: RD_POINTDEL <number|range>`) or the command to run first
/// with its arguments (`Compute it with RD_PIPERUN Storm_1.`). The command
/// line's rule keeps those as a line to type; in a dialog nobody types, so
/// here the usage is dropped (the dialog's fields are the usage) and the
/// command with its arguments reads as its button. A command with no
/// button stays, and so does any note that is not a refusal: a help line
/// that names a typed-only form says how to reach it.
pub(crate) fn refusal_in_words(text: &str) -> String {
    if !text.starts_with("Not ") || !text.contains("RD_") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("RD_") {
        let (before, from) = rest.split_at(at);
        let len = from.char_indices().find(|(i, c)| *i >= 3 && !c.is_ascii_uppercase()).map_or(from.len(), |(i, _)| i);
        let (name, after) = from.split_at(len);
        let Some(path) = civil_ribbon::place_of_line(name).map(|place| place.full_path()) else {
            out.push_str(before);
            out.push_str(name);
            rest = after;
            continue;
        };
        let lead = before.trim_end();
        if (after.starts_with(" <") || after.starts_with(" [")) && lead.ends_with([':', '?']) {
            // The usage, to the end: `Which points? RD_POINTMOVE <numbers|…`.
            out.push_str(lead.strip_suffix(':').unwrap_or(lead));
            if !out.ends_with(['.', '?']) {
                out.push('.');
            }
            return out;
        }
        // Its arguments (`Storm_1`, `EG ANALYSIS=elevation|slope`), to the
        // end of the sentence. Prose after the name (` or `, ` first`) stays.
        let args = after.strip_prefix(' ').is_some_and(|a| a.chars().next().is_some_and(|c| !c.is_lowercase()));
        let end = if args {
            let stops = [after.find([';', ')']), after.find(". "), after.ends_with('.').then(|| after.len() - 1)];
            stops.into_iter().flatten().min().unwrap_or(after.len())
        } else {
            0
        };
        out.push_str(before);
        out.push_str(&path);
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn polish_control(c: &mut DialogControl, submit: &str) {
    use DialogControl as C;
    match c {
        // A note that sends the user to another tool names its button, as a
        // refusal on the command line does (hunt 4: `Run RD_CONFLICTS.` in
        // a dialog is a name to remember and type).
        C::InfoText { text, .. } => *text = refusal_in_words(&super::common::say_the_buttons(&name_the_button(text, submit))),
        C::Checkbox { label, .. } => *label = name_the_button(&plain_label(label), submit),
        C::Text { label, .. } | C::Number { label, .. } | C::Choice { label, .. } | C::Color { label, .. } | C::FilePicker { label, .. } => *label = plain_label(label),
        C::Table { label: Some(label), .. } => *label = plain_label(label),
        C::Row { controls, .. } | C::Fields { controls, .. } => controls.iter_mut().for_each(|c| polish_control(c, submit)),
        // Text, buttons and anything new: no label beside a field.
        _ => {}
    }
}

/// `def` as the host gets it: the rules of this module applied.
pub(crate) fn polish(mut def: DialogDef) -> DialogDef {
    if let Some(rest) = def.title.strip_prefix("Civil-OCS: ") {
        def.title = rest.to_string();
    }
    let submit = def.submit_label.clone();
    for row in &mut def.rows {
        row.controls.iter_mut().for_each(|c| polish_control(c, &submit));
    }
    def
}

/// The host answers a `Fields` group with its values nested under the
/// group's id (`DialogValue::Fields`). A command reads its values by control
/// id, wherever the control sits: lift every nested value to the top, so
/// putting controls under Options changes the layout and nothing else. A
/// value already at the top wins over a nested one of the same id.
pub(crate) fn flat(response: DialogResponse) -> DialogResponse {
    fn lift(values: HashMap<String, DialogValue>, out: &mut HashMap<String, DialogValue>) {
        for (id, value) in values {
            match value {
                DialogValue::Fields(inner) => lift(inner, out),
                other => {
                    out.insert(id, other);
                }
            }
        }
    }
    match response {
        DialogResponse::Submitted(values) => {
            // Top-level values first, so they win.
            let (groups, plain): (Vec<_>, Vec<_>) = values.into_iter().partition(|(_, v)| matches!(v, DialogValue::Fields(_)));
            let mut out = HashMap::new();
            lift(groups.into_iter().collect(), &mut out);
            out.extend(plain);
            DialogResponse::Submitted(out)
        }
        cancelled => cancelled,
    }
}

/// U6: a name the dialog suggested follows the list it is made from. Call
/// it when that list changes in the open dialog: `old` is the suggestion
/// before the change and `new` the one after. The name field `id` is set
/// to `new` when it still holds `old` (the user typed nothing of their
/// own); `held` is the command's copy of the name, kept the same. `None`
/// when there is nothing to change.
pub(crate) fn follow_name(event: &ocs_plugin_api::dialog::DialogEvent, id: &str, old: &str, new: String, held: &mut String) -> Option<HashMap<String, DialogValue>> {
    let shown = match event.current_values.get(id) {
        Some(DialogValue::Text(t)) => t.trim().to_owned(),
        _ => held.clone(),
    };
    *held = shown;
    if held != old || new == old {
        return None;
    }
    *held = new.clone();
    Some(HashMap::from([(id.to_string(), DialogValue::Text(new))]))
}

/// The id of [`rebuilds_line`].
pub(crate) const REBUILDS: &str = "rebuilds";

/// What a dialog whose name opens on the object it made last says about
/// that name (user, 2026-12-02: the rebuild-by-default names stay, the
/// dialog says so): `submit` on a name there is rebuilds it, a new name
/// makes another.
pub(crate) fn rebuilds_text(submit: &str, name: &str, exists: bool) -> String {
    let name = name.trim();
    match (name.is_empty(), exists) {
        (true, _) => format!("{submit} with no name uses the suggested one. A new name makes another."),
        (false, true) => format!("{submit} rebuilds '{name}'. A new name makes another."),
        (false, false) => format!("{submit} makes '{name}'. The same name again rebuilds it."),
    }
}

/// [`rebuilds_text`] as the dialog's help line. It follows the name as it
/// is typed: see [`rebuilds_follow`].
pub(crate) fn rebuilds_line(submit: &str, name: &str, exists: bool) -> DialogControl {
    DialogControl::Label { id: REBUILDS.into(), text: rebuilds_text(submit, name, exists), align_h: None }
}

/// The answer to the name field `id` typed in: the help line of
/// [`rebuilds_line`] for the name now shown (`exists` says whether it is
/// one to rebuild). `None` for any other event.
pub(crate) fn rebuilds_follow(event: &ocs_plugin_api::dialog::DialogEvent, id: &str, submit: &str, exists: impl Fn(&str) -> bool) -> Option<HashMap<String, DialogValue>> {
    match &event.value {
        Some(DialogValue::Text(t)) if event.control_id == id && event.action == "change" => Some(HashMap::from([(REBUILDS.to_string(), DialogValue::Text(rebuilds_text(submit, t, exists(t.trim()))))])),
        _ => None,
    }
}

/// Hunt 4 (F): a list that depends on another shows only the rows that go
/// with the other's choice (an alignment's profiles, not every profile).
/// `rows` are the places of the rows shown in the whole list, and `held`
/// is what the command keeps: 0 for the list's lead row ("None",
/// "Default"), else the place in the whole list plus one. The row to show
/// as chosen (the lead row when the held one is not among them).
pub(crate) fn narrowed_index(rows: &[usize], held: usize) -> usize {
    held.checked_sub(1).and_then(|g| rows.iter().position(|r| *r == g)).map_or(0, |i| i + 1)
}

/// [`narrowed_index`] read back: what the command keeps for row `shown`
/// of the narrowed list.
pub(crate) fn narrowed_read(rows: &[usize], shown: usize) -> usize {
    shown.checked_sub(1).and_then(|i| rows.get(i)).map_or(0, |g| g + 1)
}

/// Hunt (night of 2026-11-30): the row a list of the open dialog was just
/// changed to: `Some(index)` when `event` is a change of the Choice `id`
/// to one of its `n` rows.
pub(crate) fn changed_choice(event: &ocs_plugin_api::dialog::DialogEvent, id: &str, n: usize) -> Option<usize> {
    match &event.value {
        Some(DialogValue::Choice { index, .. }) if event.control_id == id && event.action == "change" && *index < n => Some(*index),
        _ => None,
    }
}

/// The answer of an `on_dialog_action` that sets `values` in the open
/// dialog; nothing to set is no answer.
pub(crate) fn set_values(values: HashMap<String, DialogValue>) -> ocs_plugin_api::dialog::DialogActionResponse {
    use ocs_plugin_api::dialog::DialogActionResponse;
    if values.is_empty() { DialogActionResponse::None } else { DialogActionResponse::UpdateValues(values) }
}

/// A field of the open dialog as the event has it: its text, trimmed
/// (`None` when the dialog has no such text field).
pub(crate) fn shown_text(event: &ocs_plugin_api::dialog::DialogEvent, id: &str) -> Option<String> {
    match event.current_values.get(id) {
        Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
        Some(DialogValue::Number(x)) => Some(x.to_string()),
        _ => None,
    }
}

/// The values of the open dialog as the event has them, the changed
/// control's new value among them: what an OK pressed now would submit.
pub(crate) fn event_values(event: &ocs_plugin_api::dialog::DialogEvent) -> HashMap<String, DialogValue> {
    let mut values = event.current_values.clone();
    if let Some(v) = &event.value {
        values.insert(event.control_id.clone(), v.clone());
    }
    values
}

/// Whether `event` is a list of the open dialog changed to another row,
/// the list being one of `ids`.
pub(crate) fn is_list_change(event: &ocs_plugin_api::dialog::DialogEvent, ids: &[&str]) -> bool {
    event.action == "change" && ids.contains(&event.control_id.as_str()) && matches!(event.value, Some(DialogValue::Choice { .. }))
}

/// The answer of an `on_dialog_action` that shows the dialog again as the
/// command now holds it (its lists and fields refilled for a changed
/// choice, what the user typed kept).
pub(crate) fn redrawn(def: Option<DialogDef>) -> ocs_plugin_api::dialog::DialogActionResponse {
    use ocs_plugin_api::dialog::DialogActionResponse;
    def.map_or(DialogActionResponse::None, |d| DialogActionResponse::ReplaceDialog(Box::new(d)))
}

/// The values the host holds for `def` left untouched, by control id
/// (groups flattened, as [`flat`] gives a command its answer).
pub(crate) fn untouched(def: &DialogDef) -> HashMap<String, DialogValue> {
    fn walk(c: &DialogControl, map: &mut HashMap<String, DialogValue>) {
        match c {
            DialogControl::Text { id, default, .. } | DialogControl::Date { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Text(default.clone()));
            }
            DialogControl::Number { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Number(*default));
            }
            DialogControl::Checkbox { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Bool(*default));
            }
            DialogControl::Choice { id, options, default_index, .. } => {
                map.insert(id.clone(), DialogValue::Choice { index: *default_index, text: options.get(*default_index).cloned().unwrap_or_default() });
            }
            DialogControl::Color { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Color(*default));
            }
            DialogControl::FilePicker { id, default_path, .. } | DialogControl::FolderPicker { id, default_path, .. } => {
                map.insert(id.clone(), DialogValue::FilePath(default_path.clone()));
            }
            DialogControl::Table { id, rows, .. } => {
                map.insert(id.clone(), DialogValue::Table(rows.clone()));
            }
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| walk(c, map)),
            _ => {}
        }
    }
    let mut map = HashMap::new();
    def.rows.iter().flat_map(|r| r.controls.iter()).for_each(|c| walk(c, &mut map));
    map
}

/// Hunt (pattern 1): the first dialog opens on the selected (or the
/// working) alignment, corridor or surface because [`choose_alignment`]
/// moves its lists there. The command is told of each list so moved, as
/// if the user had changed it in the open dialog: whatever follows a list
/// there (a suggested name, a dependent list, prefilled fields) is right
/// when the dialog opens, not only after a change.
fn open_on_selection(command: &mut dyn InteractiveCommand, selected: &Selection) {
    let Some(def) = command.modal_dialog().map(polish) else { return };
    let mut target = Target::read(selected.alignment.as_deref().unwrap_or_default(), selected.project.as_ref());
    target.corridor = selected.corridor.clone();
    target.surface = selected.surface.clone();
    let before = untouched(&def);
    let moved = choose_alignment(def, &target);
    let mut values = untouched(&moved);
    // In the dialog's own order: a list before the lists that follow it.
    fn lists<'a>(c: &'a DialogControl, out: &mut Vec<&'a str>) {
        match c {
            DialogControl::Choice { id, .. } => out.push(id),
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| lists(c, out)),
            _ => {}
        }
    }
    let mut ids = Vec::new();
    moved.rows.iter().flat_map(|r| r.controls.iter()).for_each(|c| lists(c, &mut ids));
    for id in ids {
        let now = values.get(id).cloned();
        if now == before.get(id).cloned() {
            continue;
        }
        let event = ocs_plugin_api::dialog::DialogEvent { control_id: id.to_string(), action: "change".into(), value: now, current_values: values.clone() };
        match command.on_dialog_action(event) {
            ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(set) => values.extend(set),
            // The dialog as the command rebuilt it for the moved list.
            ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(d) => values.extend(untouched(&d)),
            _ => {}
        }
    }
}

/// Test help: change the list `id` of `command`'s dialog to row `index`,
/// as the host reports it (the other values are the dialog's untouched
/// ones, with `typed` over them).
#[cfg(test)]
pub(crate) fn change_list(command: &mut dyn InteractiveCommand, id: &str, index: usize, typed: &[(&str, DialogValue)]) -> ocs_plugin_api::dialog::DialogActionResponse {
    let def = command.modal_dialog().expect("an open dialog");
    let mut values = untouched(&def);
    values.extend(typed.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let text = match values.get(id) {
        Some(DialogValue::Choice { .. }) => control_options(&def, id).get(index).cloned().unwrap_or_default(),
        other => panic!("'{id}' is no list of this dialog: {other:?}"),
    };
    command.on_dialog_action(ocs_plugin_api::dialog::DialogEvent { control_id: id.into(), action: "change".into(), value: Some(DialogValue::Choice { index, text }), current_values: values })
}

/// Test help: the options of the list `id` of `def`.
#[cfg(test)]
pub(crate) fn control_options(def: &DialogDef, id: &str) -> Vec<String> {
    fn find(c: &DialogControl, want: &str) -> Option<Vec<String>> {
        match c {
            DialogControl::Choice { id, options, .. } if id == want => Some(options.clone()),
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().find_map(|c| find(c, want)),
            _ => None,
        }
    }
    def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| find(c, id)).unwrap_or_default()
}

/// Test help: every text the dialog shows (its notes), joined.
#[cfg(test)]
pub(crate) fn notes(def: &DialogDef) -> String {
    fn walk(c: &DialogControl, out: &mut Vec<String>) {
        match c {
            DialogControl::InfoText { text, .. } => out.push(text.clone()),
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    def.rows.iter().flat_map(|r| r.controls.iter()).for_each(|c| walk(c, &mut out));
    out.join("\n")
}

/// Test help: the event of the list `id` changed to row `index`, in a
/// dialog whose other values are `values`.
#[cfg(test)]
pub(crate) fn choice_event(id: &str, index: usize, values: &[(&str, DialogValue)]) -> ocs_plugin_api::dialog::DialogEvent {
    ocs_plugin_api::dialog::DialogEvent {
        control_id: id.into(),
        action: "change".into(),
        value: Some(DialogValue::Choice { index, text: String::new() }),
        current_values: values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
    }
}

/// Test help: the values an `on_dialog_action` answer sets (panics on any
/// other answer).
#[cfg(test)]
pub(crate) fn sets(r: ocs_plugin_api::dialog::DialogActionResponse) -> HashMap<String, DialogValue> {
    match r {
        ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(m) => m,
        other => panic!("expected UpdateValues, got {other:?}"),
    }
}

/// A collapsed **Options** group: the settings most runs leave alone, after
/// the main ones (rule 2 of section 7).
pub(crate) fn options_group(controls: Vec<DialogControl>) -> DialogControl {
    options_group_shown(controls, false)
}

/// [`options_group`], open when `shown`: a dialog that comes back with a
/// refused value, or that holds an option the user already changed, must
/// not hide it behind a folded header.
///
/// Two host limits (v2026.45, `src/ui/window/plugin_dialog.rs`): put the
/// controls directly in the group, never in a `Row` or `Column` inside it
/// (the host returns no value for those); and keep each label to about 18
/// characters (inside a group a label gets 110 px and wraps).
pub(crate) fn options_group_shown(controls: Vec<DialogControl>, shown: bool) -> DialogControl {
    DialogControl::Fields { id: "options".into(), title: Some("Options".into()), controls, collapsed: !shown }
}

/// The confirm button of a dialog that goes on to a pick: `Pick <What>`, in
/// Title Case (rule 6).
pub(crate) fn pick_label(what: &str) -> String {
    let title: Vec<String> = what
        .split_whitespace()
        .map(|w| {
            let small = ["a", "an", "the", "or", "and", "of", "on", "to"].contains(&w);
            let mut c = w.chars();
            match c.next() {
                Some(f) if !small => f.to_uppercase().collect::<String>() + c.as_str(),
                _ => w.to_string(),
            }
        })
        .collect();
    format!("Pick {}", title.join(" "))
}

/// What the drawing's selection named when the running command started
/// (set by the plugin's dispatcher).
///
/// The command's first dialog opens with the selected alignment chosen
/// (user, 2026-11-26: "it gives me a list of the alignments and I don't
/// know which one is which"), and a pick step takes the selected object as
/// its pick (`common::start_pick`). OCS opens a plugin's dialog only at a
/// command's start or after another dialog, never after a pick, so "select,
/// then run" is how a pick on screen reaches a dialog.
#[derive(Clone, Default)]
pub(crate) struct Selection {
    /// The alignment the selection is on (its first piece of one): the
    /// dialog's dropdowns open on it.
    pub(crate) alignment: Option<String>,
    /// A selected piece of that alignment, when the selection holds no
    /// other alignment: what a click on it would have picked. With two
    /// alignments selected a pick step still asks which.
    pub(crate) alignment_pick: Option<Handle>,
    /// The one profile view selected (its grid, or one of its profile
    /// lines): a piece of it, and its name.
    pub(crate) view_pick: Option<(Handle, String)>,
    /// The one profile selected by a line of it in a profile view (batch
    /// 5): Delete Profile opens with it ticked. `alignment` is its road.
    pub(crate) profile: Option<String>,
    /// The one corridor selected (batch 5): a dropdown of corridors opens
    /// on it, and `alignment` is its road when no alignment is selected.
    pub(crate) corridor: Option<String>,
    /// The one surface selected (batch 5): the dialog's first dropdown of
    /// surfaces opens on it.
    pub(crate) surface: Option<String>,
    /// The drawing's project, read when a dialog opens to tell what
    /// belongs to the alignment.
    pub(crate) project: Option<crate::project::Project>,
    /// The selection is longer than what was read for the fields above: a
    /// pick step reads the rest before it takes a pick
    /// (`crate::selected_picks`).
    pub(crate) unread: bool,
}

thread_local! {
    static SELECTION: std::cell::RefCell<Selection> = std::cell::RefCell::new(Selection::default());
}

/// Set (or, with the default, clear) what was selected when a command starts.
pub(crate) fn set_selection(selection: Selection) {
    SELECTION.with(|s| *s.borrow_mut() = selection);
}

/// What was selected when the running command started.
pub(crate) fn selection() -> Selection {
    SELECTION.with(|s| s.borrow().clone())
}

/// The selected alignment as a dialog's dropdowns see it: its name, and
/// what the project holds, to tell an object of another alignment (which
/// gives way to this one's) from an option that is no object at all
/// ("None", "Default (…)", "All corridors"), which stays.
#[derive(Clone, Default)]
pub(crate) struct Target {
    /// The selected alignment (or the road of the selected corridor or
    /// profile view); empty with only a surface selected.
    pub(crate) name: String,
    /// The selected corridor itself, when one is.
    pub(crate) corridor: Option<String>,
    /// The selected surface, when one is.
    pub(crate) surface: Option<String>,
    /// Every alignment of the project, the selected one too.
    pub(crate) alignments: Vec<String>,
    /// Every corridor, as (name, its alignment).
    pub(crate) corridors: Vec<(String, String)>,
}

impl Target {
    fn read(name: &str, project: Option<&crate::project::Project>) -> Self {
        let mut alignments: Vec<String> = project.map(|p| p.alignments().into_iter().filter_map(|d| d.name).collect()).unwrap_or_default();
        if !name.is_empty() && !alignments.iter().any(|a| a.eq_ignore_ascii_case(name)) {
            alignments.push(name.to_string());
        }
        // The longest name first: `Main Road` before `Road`.
        alignments.sort_by_key(|a| std::cmp::Reverse(a.len()));
        let corridors = project.map(|p| p.corridors().into_iter().map(|c| (c.name, c.alignment)).collect()).unwrap_or_default();
        Self { name: name.to_string(), alignments, corridors, corridor: None, surface: None }
    }

    /// The option of `options` that is the object named `name`: the name
    /// itself, before the name and then a bracket (`FG (12 points)`).
    fn names(options: &[String], name: &str) -> Option<usize> {
        let decorated = |o: &str| o.get(..name.len()).is_some_and(|h| h.eq_ignore_ascii_case(name)) && o[name.len()..].starts_with(" (");
        options.iter().position(|o| o.trim().eq_ignore_ascii_case(name)).or_else(|| options.iter().position(|o| decorated(o.trim())))
    }

    /// The alignment `option` belongs to, as the dialogs write belonging:
    /// `Design (Main Road)`, `EG (Main Road, surface)`, `Main Corr (on Main
    /// Road)`, `Main Road / SL-1`; under a "Corridor" label also a corridor
    /// by its name (`Main Corr`, `Main Corr (legend: no)`).
    fn owner(&self, label: &str, option: &str) -> Option<&str> {
        let o = option.trim().to_lowercase();
        let by_text = self.alignments.iter().find(|a| {
            let a = a.to_lowercase();
            o.ends_with(&format!("({a})")) || o.ends_with(&format!("(on {a})")) || o.contains(&format!("({a}, ")) || o.contains(&format!("(on {a}, ")) || o.starts_with(&format!("{a} / "))
        });
        if by_text.is_some() || !label.to_lowercase().contains("corridor") {
            return by_text.map(String::as_str);
        }
        let named = |c: &str| {
            let c = c.to_lowercase();
            o == c || o.strip_prefix(&c).is_some_and(|rest| rest.starts_with(" ("))
        };
        // An exact name before a decorated one: `Main` is not `Main (old)`.
        let exact = self.corridors.iter().find(|(c, _)| o == c.to_lowercase());
        exact.or_else(|| self.corridors.iter().filter(|(c, _)| named(c)).max_by_key(|(c, _)| c.len())).map(|(_, a)| a.as_str())
    }
}

/// Whether a dropdown lists alignments by name: its label starts with
/// "Alignment", or is "Road" (Cul-de-sac).
fn lists_alignments(label: &str) -> bool {
    let l = label.trim().to_lowercase();
    l.starts_with("alignment") || l == "road"
}

/// `def` with every dropdown on the selected alignment (B10a, 2026-11-30):
///
/// * a list of alignments (see [`lists_alignments`]) gets the option that
///   is its name, or its name and then a dash or a bracket ("Main Road —
///   FG", "Main Road (2 profiles)");
/// * any other list whose chosen option belongs to another alignment (a
///   profile, a corridor, a sample line group: see [`Target::owner`]) gets
///   the first option that belongs to this one. A chosen option that is no
///   object ("None", "Default (…)") stays: the user did not ask for one.
///
/// As if the user had chosen it: every dialog already takes a changed
/// choice on its confirm button (names that follow the choice follow it,
/// lists of the alignment's profiles refill).
///
/// Batch 5, for the object selected itself: a list under a label holding
/// "corridor" opens on the selected corridor, and the dialog's **first**
/// list under a label holding "surface" on the selected surface (a second
/// one is what it is compared with or pasted into).
fn choose_alignment(mut def: DialogDef, target: &Target) -> DialogDef {
    fn walk(c: &mut DialogControl, target: &Target, surface_done: &mut bool) {
        match c {
            DialogControl::Choice { label, options, default_index, .. } => {
                let name = target.name.as_str();
                let about = label.to_lowercase();
                if let Some(i) = target.corridor.as_deref().filter(|_| about.contains("corridor")).and_then(|c| Target::names(options, c)) {
                    *default_index = i;
                    return;
                }
                if let Some(i) = target.surface.as_deref().filter(|_| about.contains("surface") && !*surface_done).and_then(|s| Target::names(options, s)) {
                    *default_index = i;
                    *surface_done = true;
                    return;
                }
                if name.is_empty() {
                    return;
                }
                if lists_alignments(label) {
                    let is = |o: &str| o.trim().eq_ignore_ascii_case(name);
                    let starts = |o: &str| {
                        let o = o.trim();
                        o.get(..name.len()).is_some_and(|h| h.eq_ignore_ascii_case(name)) && o[name.len()..].trim_start().starts_with(['\u{2014}', '-', '\u{2013}', '('])
                    };
                    // The name itself before a longer one: `Main` is not
                    // `Main (old)`. Among decorated options the chosen
                    // one stays ("Main Road — FG 2" was put there).
                    if let Some(i) = options.iter().position(|o| is(o)) {
                        *default_index = i;
                        return;
                    }
                    if options.get(*default_index).is_some_and(|o| starts(o)) {
                        return;
                    }
                    if let Some(i) = options.iter().position(|o| starts(o)) {
                        *default_index = i;
                        return;
                    }
                }
                let ours = |o: &str| target.owner(label, o).is_some_and(|a| a.eq_ignore_ascii_case(name));
                let of_another = options.get(*default_index).is_some_and(|o| target.owner(label, o).is_some_and(|a| !a.eq_ignore_ascii_case(name)));
                if of_another {
                    if let Some(i) = options.iter().position(|o| ours(o)) {
                        *default_index = i;
                    }
                }
            }
            DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter_mut().for_each(|c| walk(c, target, surface_done)),
            _ => {}
        }
    }
    let mut surface_done = false;
    def.rows.iter_mut().flat_map(|r| r.controls.iter_mut()).for_each(|c| walk(c, target, &mut surface_done));
    def
}

/// A command whose dialogs go to the host through [`polish`]. Everything
/// else is the command's own. `.1`: the alignment selected when it
/// started, for its first dialog only (cleared on the first answer); the
/// project is read when that dialog is first asked for.
///
/// `.2`: the project the command started in. A submitted dialog that has
/// a list of alignments names the alignment the command goes on with: it
/// is written down as the project's working alignment (B10b).
///
/// `.3`: its first step (A6). Until the user answers it, the prompt names
/// the command as its ribbon button does ([`super::common::first_prompt`]).
///
/// `.4`: the last click given to the command ([`Repeat`]).
///
/// `.5`: the label of the version-history save a step of the command
/// makes when it writes the project itself ([`Polished::saved`]).
struct Polished(Box<dyn InteractiveCommand>, std::cell::RefCell<Option<Preset>>, Option<crate::project::Project>, FirstStep, Repeat, String);

impl Polished {
    /// Run one step of the command (a click, Enter, a dialog's answer or
    /// one of its buttons) as a command of the version history: the host
    /// calls these steps outside the dispatcher, so a step that writes the
    /// project itself, with no line dispatched, would leave no save
    /// (`civil_engine::history::command`). A step that only asks for the
    /// next pick or dispatches a line writes nothing and makes none.
    fn saved<T>(&mut self, step: impl FnOnce(&mut Self) -> T) -> T {
        match self.2.as_ref().map(|p| p.dir.clone()) {
            Some(dir) => {
                let label = self.5.clone();
                civil_engine::history::command::scoped(&dir, &label, || step(self))
            }
            None => step(self),
        }
    }
}

/// Hunt (pattern 2): a click that arrives twice. The host can deliver one
/// click twice, and a hurried user double-clicks. In a pick where a second
/// click on the same spot undoes the first (the picks that say "click the
/// last mark again to remove it", a direction that flips) the two cancel
/// out and nothing seems to happen. The same click at the same place
/// within [`Repeat::WINDOW`] is one click: the second is dropped, for
/// every pick of every command.
#[derive(Default)]
struct Repeat(Option<(std::time::Instant, Option<Handle>, [f64; 3])>);

impl Repeat {
    /// Long enough for a double-click, too short for a second look at the
    /// drawing and a deliberate click on the same mark.
    const WINDOW: std::time::Duration = std::time::Duration::from_millis(250);

    /// Whether the click (`handle`: the object it picked) at `pt`, arriving
    /// `now`, repeats the last one. A click that does not is remembered.
    fn is(&mut self, now: std::time::Instant, handle: Option<Handle>, pt: [f64; 3]) -> bool {
        let same = self.0.as_ref().is_some_and(|(at, h, p)| now.saturating_duration_since(*at) < Self::WINDOW && *h == handle && p.iter().zip(&pt).all(|(a, b)| a.to_bits() == b.to_bits()));
        if !same {
            self.0 = Some((now, handle, pt));
        }
        same
    }

    /// The command has answered the click just given, at `now`. The window
    /// runs from here (review B): a second delivery waits its turn behind a
    /// slow first step (a pick that reads a corridor takes longer than the
    /// window), and would otherwise come through as a click of its own.
    fn answered(&mut self, now: std::time::Instant) {
        if let Some((at, ..)) = &mut self.0 {
            *at = now;
        }
    }
}

/// A command's first step: still `waiting` for its answer, whether it is a
/// dialog (read once, when the prompt is first asked for), and the pressed
/// button's name when the running line has its own.
struct FirstStep {
    waiting: bool,
    dialog: std::cell::OnceCell<bool>,
    pressed: Option<(String, String)>,
}

/// The alignment a dialog was answered for: the option chosen in its first
/// list of alignments ([`lists_alignments`]), as one of `names` (the name
/// itself, or the name and then a dash or a bracket: "Main Road — FG").
/// `None` for a dialog with no such list, and for an option that is no
/// alignment ("All alignments").
fn answered_alignment(def: &DialogDef, values: &HashMap<String, DialogValue>, names: &[String]) -> Option<String> {
    fn list(c: &DialogControl) -> Option<(&str, &[String])> {
        match c {
            DialogControl::Choice { id, label, options, .. } if lists_alignments(label) => Some((id.as_str(), options.as_slice())),
            DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().find_map(list),
            _ => None,
        }
    }
    let (id, options) = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(list)?;
    let Some(DialogValue::Choice { index, .. }) = values.get(id) else { return None };
    let option = options.get(*index)?.trim();
    let decorated = |name: &str| option.get(..name.len()).is_some_and(|h| h.eq_ignore_ascii_case(name)) && option[name.len()..].trim_start().starts_with(['\u{2014}', '-', '\u{2013}', '(']);
    let exact = names.iter().find(|n| option.eq_ignore_ascii_case(n));
    // The longest name first: `Main Road` before `Main`.
    exact.or_else(|| names.iter().filter(|n| decorated(n)).max_by_key(|n| n.len())).cloned()
}

/// The selection waiting for a command's first dialog.
enum Preset {
    Selected(Box<Selection>),
    Read(Target),
}

impl InteractiveCommand for Polished {
    fn prompt(&self) -> String {
        let prompt = self.0.prompt();
        if !self.3.waiting {
            return prompt;
        }
        let dialog = *self.3.dialog.get_or_init(|| self.0.modal_dialog().is_some());
        super::common::first_prompt(&prompt, dialog, self.3.pressed.as_ref())
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.4.is(std::time::Instant::now(), None, pt) {
            return CommandStep::NeedPoint;
        }
        self.3.waiting = false;
        let step = self.saved(|s| s.0.on_point(pt));
        self.4.answered(std::time::Instant::now());
        step
    }
    fn on_enter(&mut self) -> CommandStep {
        self.3.waiting = false;
        self.4 = Repeat::default();
        self.saved(|s| s.0.on_enter())
    }
    fn needs_object_pick(&self) -> bool {
        self.0.needs_object_pick()
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        if self.4.is(std::time::Instant::now(), Some(handle), pt) {
            return CommandStep::NeedPoint;
        }
        self.3.waiting = false;
        let step = self.saved(|s| s.0.on_object_pick(handle, pt));
        self.4.answered(std::time::Instant::now());
        step
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.0.on_cursor_move(pt)
    }
    fn is_selection_gathering(&self) -> bool {
        self.0.is_selection_gathering()
    }
    fn accepts_drag_selection(&self) -> bool {
        self.0.accepts_drag_selection()
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.3.waiting = false;
        self.4 = Repeat::default();
        self.saved(|s| s.0.on_selection_complete(handles))
    }
    fn selection_rejects_locked_layers(&self) -> bool {
        self.0.selection_rejects_locked_layers()
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        let def = self.0.modal_dialog().map(polish)?;
        let mut preset = self.1.borrow_mut();
        if let Some(Preset::Selected(selected)) = preset.as_ref() {
            let mut target = Target::read(selected.alignment.as_deref().unwrap_or_default(), selected.project.as_ref());
            target.corridor = selected.corridor.clone();
            target.surface = selected.surface.clone();
            *preset = Some(Preset::Read(target));
        }
        Some(match preset.as_ref() {
            Some(Preset::Read(target)) => choose_alignment(def, target),
            _ => def,
        })
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.1.borrow_mut().take();
        self.3.waiting = false;
        self.4 = Repeat::default();
        let response = flat(response);
        if let (Some(p), DialogResponse::Submitted(values)) = (&self.2, &response) {
            let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
            if let Some(name) = self.0.modal_dialog().and_then(|def| answered_alignment(&def, values, &names)) {
                p.set_working_alignment(&name);
            }
        }
        self.saved(|s| s.0.on_dialog_response(response))
    }
    fn take_pending_panel_updates(&mut self) -> Vec<(String, HashMap<String, DialogValue>)> {
        self.0.take_pending_panel_updates()
    }
    /// A button pressed, a tick set, a list changed or a field edited in the
    /// open dialog (batch 14). The command answers it in its own
    /// `on_dialog_action`, reading the values by control id as it reads a
    /// submitted dialog ([`flat`]): `UpdateValues` sets values of the open
    /// dialog (a tick, a text, a list's choice, `<id>:visible`), and
    /// `ReplaceDialog` rebuilds it (new lists). It is no answer to the
    /// step, so the first prompt stays.
    fn on_dialog_action(&mut self, mut event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if let DialogResponse::Submitted(values) = flat(DialogResponse::Submitted(std::mem::take(&mut event.current_values))) {
            event.current_values = values;
        }
        use ocs_plugin_api::dialog::DialogActionResponse;
        let answered = self.saved(|s| s.0.on_dialog_action(event.clone()));
        match answered {
            // The rules every dialog shares: a new group's name typed
            // moves its list to `A new group` (U5).
            DialogActionResponse::None if event.control_id == super::group_pick::NEW_NAME => {
                self.0.modal_dialog().and_then(|def| super::group_pick::follow_new_name(&def, &event)).map_or(DialogActionResponse::None, DialogActionResponse::UpdateValues)
            }
            // A dialog shown in place of the open one follows the same
            // rules as one that opens.
            DialogActionResponse::ReplaceDialog(def) => DialogActionResponse::ReplaceDialog(Box::new(polish(*def))),
            answered => answered,
        }
    }
}

/// `command`, with its dialogs going through [`polish`]. Every
/// `start_interactive` call passes its command through here (a test reads
/// the sources for one that does not).
pub(crate) fn polished(mut command: Box<dyn InteractiveCommand>) -> Box<dyn InteractiveCommand> {
    let selection = selection();
    let selected = selection.alignment.is_some() || selection.corridor.is_some() || selection.surface.is_some();
    if selected {
        open_on_selection(command.as_mut(), &selection);
    }
    let project = selection.project.clone();
    let first = FirstStep { waiting: true, dialog: std::cell::OnceCell::new(), pressed: super::common::pressed_name() };
    Box::new(Polished(command, std::cell::RefCell::new(selected.then(|| Preset::Selected(Box::new(selection)))), project, first, Repeat::default(), super::common::command_save_label()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Batch 14: an event of the open dialog reaches the command with its
    /// values read by control id (a group's values lifted), and what the
    /// command leaves unanswered gets the shared rules (a new group's name
    /// typed chooses `A new group`).
    #[test]
    fn dialog_events_reach_the_command_then_the_shared_rules() {
        use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent};
        struct One;
        impl InteractiveCommand for One {
            fn prompt(&self) -> String {
                String::new()
            }
            fn on_point(&mut self, _: [f64; 3]) -> CommandStep {
                CommandStep::NeedPoint
            }
            fn on_enter(&mut self) -> CommandStep {
                CommandStep::Done
            }
            fn modal_dialog(&self) -> Option<DialogDef> {
                Some(super::super::group_pick::join_controls("group", "Point group", &["Topo".to_string()], "").into_iter().fold(<DialogDef>::new("New Points"), |d, c| d.with_control(c)))
            }
            fn on_dialog_action(&mut self, e: DialogEvent) -> DialogActionResponse {
                // Its own button, and only with the nested value in reach.
                if e.control_id == "mine" && e.current_values.contains_key("inner") { DialogActionResponse::Submit } else { DialogActionResponse::None }
            }
        }
        let mut c = polished(Box::new(One));
        let nested = HashMap::from([("opts".to_string(), DialogValue::Fields(HashMap::from([("inner".to_string(), DialogValue::Bool(true))])))]);
        let event = |id: &str, value: Option<DialogValue>| DialogEvent { control_id: id.into(), action: "change".into(), value, current_values: nested.clone() };
        assert_eq!(c.on_dialog_action(event("mine", None)), DialogActionResponse::Submit);
        let DialogActionResponse::UpdateValues(set) = c.on_dialog_action(event(super::super::group_pick::NEW_NAME, Some(DialogValue::Text("Trees".into())))) else { panic!("the shared rule") };
        assert!(matches!(set.get("group"), Some(DialogValue::Choice { index: 2, .. })), "{set:?}");
        assert_eq!(c.on_dialog_action(event("other", Some(DialogValue::Text("x".into())))), DialogActionResponse::None);
    }

    /// Hunt (pattern 2): a click delivered twice is one click, so a pick
    /// whose second click on the same spot undoes the first still works.
    #[test]
    fn a_click_that_arrives_twice_is_one_click() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut r = Repeat::default();
        let (a, b) = ([1.0, 2.0, 0.0], [1.0, 2.5, 0.0]);
        assert!(!r.is(t0, None, a), "the first click");
        assert!(r.is(t0 + Duration::from_millis(5), None, a), "the same click again, at once: dropped");
        assert!(r.is(t0 + Duration::from_millis(200), None, a), "a double-click: dropped");
        assert!(!r.is(t0 + Duration::from_millis(210), None, b), "another place is another click");
        assert!(!r.is(t0 + Duration::from_millis(215), Some(Handle::from(7u64)), b), "an object pick is not the point click before it");
        assert!(r.is(t0 + Duration::from_millis(216), Some(Handle::from(7u64)), b));
        assert!(!r.is(t0 + Duration::from_millis(900), Some(Handle::from(7u64)), b), "later, on purpose: a click (it takes the last mark back)");
        // A slow first step: the window runs from its answer, so the
        // second delivery waiting behind it is still the same click.
        let mut r = Repeat::default();
        assert!(!r.is(t0, None, a));
        r.answered(t0 + Duration::from_millis(800));
        assert!(r.is(t0 + Duration::from_millis(805), None, a), "delivered twice, behind a slow step");
        assert!(!r.is(t0 + Duration::from_millis(1100), None, a), "a new click, 300 ms after the answer");

        // Through the wrapper: the toggle below ends up on, not off again.
        struct Toggle(bool, u32);
        impl InteractiveCommand for Toggle {
            fn prompt(&self) -> String {
                String::new()
            }
            fn on_point(&mut self, _: [f64; 3]) -> CommandStep {
                self.0 = !self.0;
                self.1 += 1;
                if self.1 >= 2 { CommandStep::Done } else { CommandStep::NeedPoint }
            }
            fn on_enter(&mut self) -> CommandStep {
                CommandStep::NeedPoint
            }
        }
        let mut c = polished(Box::new(Toggle(false, 0)));
        assert!(matches!(c.on_point(a), CommandStep::NeedPoint));
        assert!(matches!(c.on_point(a), CommandStep::NeedPoint), "the repeat is dropped: the command is still picking");
        assert!(matches!(c.on_point(b), CommandStep::Done), "the second real click is the command's second");
        // An Enter between two clicks on one spot: both count.
        let mut c = polished(Box::new(Toggle(false, 0)));
        let _ = c.on_point(a);
        let _ = c.on_enter();
        assert!(matches!(c.on_point(a), CommandStep::Done));
    }

    /// U6: a suggested name follows its list while the field still holds
    /// the suggestion; a typed name stays.
    #[test]
    fn a_suggested_name_follows_until_one_is_typed() {
        let event = |shown: &str| ocs_plugin_api::dialog::DialogEvent {
            control_id: "alignment".into(),
            action: "change".into(),
            value: None,
            current_values: HashMap::from([("name".to_string(), DialogValue::Text(shown.into()))]),
        };
        let mut held = "L100 Corridor".to_string();
        let set = follow_name(&event(" L100 Corridor "), "name", "L100 Corridor", "L200 Corridor".into(), &mut held).unwrap();
        assert_eq!(set, HashMap::from([("name".to_string(), DialogValue::Text("L200 Corridor".into()))]));
        assert_eq!(held, "L200 Corridor");
        assert_eq!(follow_name(&event("Mine"), "name", "L200 Corridor", "L100 Corridor".into(), &mut held), None);
        assert_eq!(held, "Mine", "the typed name is kept as the command's own");
        assert_eq!(follow_name(&event("Same"), "name", "Same", "Same".into(), &mut held), None, "nothing to change");
    }

    /// An alignment selected when the command started: the first dialog
    /// opens with it chosen (a plain list, or "alignment — profile" pairs,
    /// also inside Options), and only until the first answer.
    #[test]
    fn the_selected_alignment_is_chosen_in_the_first_dialog() {
        struct Two(u8);
        impl InteractiveCommand for Two {
            fn prompt(&self) -> String {
                String::new()
            }
            fn on_point(&mut self, _: [f64; 3]) -> CommandStep {
                CommandStep::NeedPoint
            }
            fn on_enter(&mut self) -> CommandStep {
                CommandStep::Done
            }
            fn modal_dialog(&self) -> Option<DialogDef> {
                Some(<DialogDef>::new("Create Corridor")
                    .with_control(DialogControl::Choice { id: "a".into(), label: "Alignment".into(), options: vec!["Main".into(), "Side Road".into()], default_index: 0 })
                    .with_control(DialogControl::Choice { id: "p".into(), label: "Alignment and design profile".into(), options: vec!["Main \u{2014} FG".into(), "Side \u{2014} FG".into(), "Side Road \u{2014} FG".into()], default_index: 0 })
                    .with_control(DialogControl::Choice { id: "s".into(), label: "Surface".into(), options: vec!["Side Road".into(), "x".into()], default_index: 1 }))
            }
            fn on_dialog_response(&mut self, _: DialogResponse) -> CommandStep {
                self.0 += 1;
                CommandStep::NeedPoint
            }
        }
        let index = |d: &DialogDef, id: &str| d.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::Choice { id: i, default_index, .. } if i == id => Some(*default_index),
            _ => None,
        });
        set_selection(Selection { alignment: Some("side road".into()), ..Default::default() });
        let mut c = polished(Box::new(Two(0)));
        set_selection(Selection::default());
        let d = c.modal_dialog().unwrap();
        assert_eq!((index(&d, "a"), index(&d, "p"), index(&d, "s")), (Some(1), Some(2), Some(1)), "only alignment choices, the whole name");
        c.on_dialog_response(DialogResponse::Cancelled);
        assert_eq!(index(&c.modal_dialog().unwrap(), "a"), Some(0), "the next dialog is the command's own");
        // Nothing selected: as the command made it.
        let c = polished(Box::new(Two(0)));
        assert_eq!(index(&c.modal_dialog().unwrap(), "a"), Some(0));
    }

    /// B10a: every dropdown whose chosen option belongs to another
    /// alignment moves to the selected one's (profiles, corridors, sample
    /// line groups, in each way the dialogs write belonging). An option
    /// that is no object stays chosen, and so does a list of other things.
    #[test]
    fn every_dropdown_of_the_selected_alignment_opens_on_it() {
        let target = Target {
            name: "Side Road".into(),
            alignments: vec!["Main Road".into(), "Side Road".into(), "Road".into()],
            corridors: vec![("Main Corr".into(), "Main Road".into()), ("Side Corr".into(), "Side Road".into()), ("Side Corr 2".into(), "Side Road".into())],
            ..Default::default()
        };
        let choice = |label: &str, options: &[&str], default_index: usize| DialogControl::Choice { id: label.into(), label: label.into(), options: options.iter().map(|o| o.to_string()).collect(), default_index };
        // (label, options, the index the command chose, the index shown)
        let cases: &[(&str, &[&str], usize, usize)] = &[
            ("Profile", &["Design (Main Road)", "Side FG (Side Road)", "None: only save the setting"], 0, 1),
            ("Profile to check", &["Design (Main Road)", "Side FG (Side Road)"], 0, 1),
            ("Profile to copy", &["Design (Main Road)", "EG Profile (Main Road, surface)", "Side EG (Side Road, surface)", "Side FG (Side Road)"], 0, 2),
            ("Profile (report)", &["Design (on Main Road)", "Side EG (on Side Road)"], 0, 1),
            ("Corridor", &["Main Corr", "Side Corr", "Side Corr 2"], 0, 1),
            ("Corridor", &["Main Corr (on Main Road)", "Side Corr (on Side Road)"], 0, 1),
            ("Corridor (legend)", &["Main Corr (legend: no)", "Side Corr 2 (legend: no)", "Side Corr (legend: no)"], 0, 1),
            ("Road", &["Main Road", "Side Road"], 0, 1),
            ("Alignment", &["Main Road (2 profiles)", "Side Road (2 profiles)"], 0, 1),
            ("Sample line group", &["Main Road / SL-1", "Side Road / SL-1"], 0, 1),
            ("Object", &["Main Road / Design", "Side Road / Side FG"], 0, 1),
            // Already on it: the command's own choice among them stays.
            ("Corridor", &["Main Corr", "Side Corr", "Side Corr 2"], 2, 2),
            // No object chosen: nothing was asked for.
            ("EG (cut/fill against)", &["Default (the first surface profile other than the reported one)", "Design (on Main Road)", "Side EG (on Side Road)"], 0, 0),
            ("Minus profile", &["(none)", "Main Road / Design", "Side Road / Side FG"], 0, 0),
            ("Corridor", &["All corridors", "Main Corr", "Side Corr"], 0, 0),
            ("Onto alignment", &["Same alignment", "Main Road", "Side Road"], 0, 0),
            // Not the alignment's: a surface or an assembly of that name,
            // a corridor's name under another label, two roads at once.
            ("Surface", &["Main Road", "Side Road"], 0, 0),
            ("Assembly", &["Road", "Side Road"], 0, 0),
            ("Style of", &["Main Corr", "Side Corr"], 0, 0),
            ("Primary road", &["Main Road", "Side Road"], 0, 0),
            // The alignment has none here: the list stays as it was.
            ("Corridor", &["Main Corr"], 0, 0),
        ];
        for (label, options, chosen, shown) in cases {
            let def = <DialogDef>::new("Test").with_control(options_group(vec![choice(label, options, *chosen)]));
            let out = choose_alignment(def, &target);
            let DialogControl::Fields { controls, .. } = &out.rows[0].controls[0] else { panic!() };
            let DialogControl::Choice { default_index, .. } = &controls[0] else { panic!() };
            assert_eq!(default_index, shown, "{label}: {options:?}");
        }
        // `Road` is an alignment too: `(Main Road)` is not its.
        let road = Target { name: "Road".into(), ..target.clone() };
        assert_eq!(road.owner("Profile", "Design (Main Road)"), Some("Main Road"));
        assert_eq!(road.owner("Profile", "FG (Road)"), Some("Road"));
        assert_eq!(target.owner("Profile", "None"), None);
        // With no project to read, only the selected alignment is known:
        // nothing can be told to belong to another, so nothing moves.
        let alone = Target::read("Side Road", None);
        assert_eq!((alone.alignments.as_slice(), alone.corridors.len()), (&["Side Road".to_string()][..], 0));
    }

    /// Batch 5: the selected corridor or surface itself is chosen. A list
    /// of corridors opens on the selected one (not the first of its road);
    /// the first list of surfaces opens on the selected surface and a
    /// second one is left alone; with only a surface selected no list of
    /// alignments is touched.
    #[test]
    fn the_selected_corridor_or_surface_is_chosen_in_the_dialog() {
        let choice = |label: &str, options: &[&str], default_index: usize| DialogControl::Choice { id: label.into(), label: label.into(), options: options.iter().map(|o| o.to_string()).collect(), default_index };
        let shown = |def: DialogDef| -> Vec<usize> {
            def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| if let DialogControl::Choice { default_index, .. } = c { Some(*default_index) } else { None }).collect()
        };
        let corridor = Target {
            name: "Side Road".into(),
            alignments: vec!["Main Road".into(), "Side Road".into()],
            corridors: vec![("Main Corr".into(), "Main Road".into()), ("Side Corr".into(), "Side Road".into()), ("Side Corr 2".into(), "Side Road".into())],
            corridor: Some("Side Corr 2".into()),
            surface: None,
        };
        let def = <DialogDef>::new("Test")
            .with_control(choice("Corridor", &["Main Corr", "Side Corr", "Side Corr 2"], 0))
            .with_control(choice("Corridor (legend)", &["Main Corr (legend: no)", "Side Corr (legend: no)", "Side Corr 2 (legend: no)"], 0))
            .with_control(choice("Alignment", &["Main Road", "Side Road"], 0))
            .with_control(choice("Style of", &["Main Corr", "Side Corr 2"], 0));
        assert_eq!(shown(choose_alignment(def, &corridor)), [2, 2, 1, 0]);

        let surface = Target { surface: Some("FG".into()), ..Target::read("", None) };
        assert!(surface.alignments.is_empty(), "no alignment is selected: none is made up");
        let def = <DialogDef>::new("Test")
            .with_control(choice("Surface", &["EG", "Side FG", "FG (12 points)"], 0))
            .with_control(choice("Comparison surface", &["EG", "FG"], 0))
            .with_control(choice("Alignment", &["(none)", "Main Road"], 1))
            .with_control(choice("Profile", &["Design (Main Road)"], 0));
        assert_eq!(shown(choose_alignment(def, &surface)), [2, 0, 1, 0]);
        // A surface the list does not hold: nothing moves.
        let def = <DialogDef>::new("Test").with_control(choice("Surface", &["EG", "Side FG"], 1));
        assert_eq!(shown(choose_alignment(def, &surface)), [1]);
    }

    /// Hunt 4: a refusal in a dialog drops the typed line's usage and names
    /// the button of a command it sends the user to; a help line and a
    /// command with no button are left as written.
    #[test]
    fn a_refusal_in_a_dialog_names_buttons_and_drops_the_usage() {
        let said = |t: &str| {
            let d = polish(confirm("T", t, "OK"));
            notes(&d)
        };
        assert_eq!(said("Not applied: Give the point numbers: RD_POINTDEL <number|range>"), "Not applied: Give the point numbers.");
        assert_eq!(said("Not applied: Which points? RD_POINTMOVE <numbers|*|Point group> (Move north | Rotate by)"), "Not applied: Which points?");
        let run = said("Not applied: Pipe network 'Storm 1' has no results yet. Compute it with RD_PIPERUN Storm_1.");
        assert!(run.starts_with("Not applied: Pipe network 'Storm 1' has no results yet. Compute it with ") && run.ends_with('.') && !run.contains("RD_") && !run.contains("Storm_1"), "{run}");
        let style = said("Not applied: Surface 'EG' has no analysis; set one first with RD_SURFSTYLE EG ANALYSIS=elevation|slope|direction.");
        assert!(style.ends_with("\u{203a} Surface Style.") && !style.contains("RD_") && !style.contains("ANALYSIS"), "{style}");
        let check = said("Not applied: Project 'P' has no interference check yet. Run RD_CONFLICTS.");
        assert!(check.contains("Press ") && check.ends_with("Conflict Check.") && !check.contains("RD_"), "{check}");
        let two = said("Not set: it needs a volume surface (RD_SURFVOLTIN or RD_SURFVOLGRID): its elevations are the depths.");
        assert!(!two.contains("RD_") && two.contains(" or ") && two.ends_with("): its elevations are the depths."), "{two}");
        // No button (typed only), and a help line: as written.
        assert_eq!(said("Not fetched: the source needs a key: RD_IMAGERYKEY MAPBOX=<token>"), "Not fetched: the source needs a key: RD_IMAGERYKEY MAPBOX=<token>");
        let help = "The rational and sanitary flows are typed: RD_PIPEFLOW <network> RATIONAL RP=<years>, or SANITARY.";
        assert_eq!(said(help), help);
    }

    #[test]
    fn labels_lose_their_trailing_colon_everywhere_in_a_dialog() {
        assert_eq!(plain_label("Surface:"), "Surface");
        assert_eq!(plain_label("Station grid (m): "), "Station grid (m)");
        assert_eq!(plain_label("Name"), "Name");
        assert_eq!(plain_label("Scale 1:500"), "Scale 1:500", "only a trailing colon");
        // (`<DialogDef>::new`: this is not a dialog for docs/dialogs-hunt.md to list.)
        let def = <DialogDef>::new("Civil-OCS: Create Corridor")
            .with_control(DialogControl::InfoText { text: "Not built: pick a profile:".into(), align_h: None })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name:".into(), default: "A:".into() })
            .with_control(DialogControl::Row {
                controls: vec![DialogControl::Checkbox { id: "t".into(), label: "Main Road".into(), default: true }, DialogControl::Choice { id: "c".into(), label: "Profile: ".into(), options: vec!["FG:".into()], default_index: 0 }],
                align_h: None,
                align_v: None,
            })
            .with_control(options_group(vec![DialogControl::Number { id: "n".into(), label: "Section spacing (m):".into(), default: 10.0, min: Some(0.1), max: None, step: None }]))
            .with_control(DialogControl::FilePicker { id: "f".into(), label: "File:".into(), default_path: String::new(), filter_name: String::new(), extensions: Vec::new(), save: false });
        let d = polish(def);
        assert_eq!(d.title, "Create Corridor");
        fn labels(c: &DialogControl, out: &mut Vec<String>) {
            match c {
                DialogControl::Text { label, .. } | DialogControl::Number { label, .. } | DialogControl::Checkbox { label, .. } | DialogControl::Choice { label, .. } | DialogControl::FilePicker { label, .. } => {
                    out.push(label.clone())
                }
                DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| labels(c, out)),
                _ => {}
            }
        }
        let mut got = Vec::new();
        d.rows.iter().flat_map(|r| &r.controls).for_each(|c| labels(c, &mut got));
        assert_eq!(got, ["Name", "Main Road", "Profile", "Section spacing (m)", "File"]);
        // The confirm button is named where the text said OK.
        assert_eq!(name_the_button("After OK, pick the PIs. OK?", "Pick PIs"), "After Pick PIs, pick the PIs. OK?");
        assert_eq!(name_the_button("Clear all ticks (on OK the list opens again)", "Next"), "Clear all ticks (on Next the list opens again)");
        assert_eq!(name_the_button("After OK, pick", "OK"), "After OK, pick", "a dialog whose button is OK keeps its text");
        assert_eq!(name_the_button("BOOK, LOOK and OKAY", "Draw"), "BOOK, LOOK and OKAY");
        // Text that is not a label is left as written: a message, a
        // default value, a choice.
        let text = d.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        });
        assert_eq!(text.as_deref(), Some("Not built: pick a profile:"));
        assert!(d.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Text { default, .. } if default == "A:")));
    }

    #[test]
    fn the_options_group_is_collapsed_and_a_pick_button_is_title_case() {
        assert!(matches!(options_group(Vec::new()), DialogControl::Fields { collapsed: true, title: Some(t), .. } if t == "Options"));
        assert!(matches!(options_group_shown(Vec::new(), true), DialogControl::Fields { collapsed: false, .. }), "open when something in it needs to be seen");
        assert_eq!(pick_label("footprint"), "Pick Footprint");
        assert_eq!(pick_label("line or arc"), "Pick Line or Arc");
        assert_eq!(pick_label("PIs"), "Pick PIs");
        assert_eq!(pick_label("corner"), "Pick Corner");
    }

    #[test]
    fn values_under_a_group_come_back_by_their_own_id() {
        let nested = HashMap::from([
            ("name".to_string(), DialogValue::Text("Main".into())),
            (
                "options".to_string(),
                DialogValue::Fields(HashMap::from([
                    ("freq".to_string(), DialogValue::Text("10".into())),
                    ("deep".to_string(), DialogValue::Fields(HashMap::from([("pick".to_string(), DialogValue::Bool(true))]))),
                    ("name".to_string(), DialogValue::Text("shadowed".into())),
                ])),
            ),
        ]);
        let DialogResponse::Submitted(got) = flat(DialogResponse::Submitted(nested)) else { panic!("submitted stays submitted") };
        assert_eq!(got.get("freq"), Some(&DialogValue::Text("10".into())));
        assert_eq!(got.get("pick"), Some(&DialogValue::Bool(true)));
        assert_eq!(got.get("name"), Some(&DialogValue::Text("Main".into())), "the top-level value wins");
        assert!(!got.contains_key("options") && !got.contains_key("deep"), "no group id is left as a value");
        assert_eq!(flat(DialogResponse::Cancelled), DialogResponse::Cancelled);
    }

    /// Every command is started through [`polished`]: no source starts one
    /// raw, so no dialog can miss the rules.
    #[test]
    fn every_command_starts_through_polished() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let (mut starts, mut raw) = (0, Vec::new());
        for f in files {
            // This file names the call in its own text.
            if f.ends_with("dialog_rules.rs") {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&f).unwrap().lines().enumerate() {
                let Some(at) = line.find(".start_interactive(") else { continue };
                starts += 1;
                if !line[at..].starts_with(".start_interactive(crate::commands::polished(") {
                    raw.push(format!("{}:{}", f.display(), n + 1));
                }
            }
        }
        assert!(starts > 200, "only {starts} start_interactive calls found");
        assert!(raw.is_empty(), "commands started without polished(): {raw:?}");
    }
}
