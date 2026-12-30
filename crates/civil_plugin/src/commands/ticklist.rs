// SPDX-License-Identifier: GPL-3.0-or-later
//! What the tick-list dialogs share (batch 14): **Tick All** and **Untick
//! All** as real buttons, and a filter that follows the typing.
//!
//! A button in a command's modal dialog reaches that command's
//! `on_dialog_action` (host api v17 and up), and so does every edit of a
//! text field (action `change`). The answer `UpdateValues` changes the open
//! dialog in place: a `Bool` sets a tick, and a `Visible` under
//! `<id>:visible` hides or shows a row. Nothing is submitted, so the dialog's
//! own button keeps one meaning: do the thing.
//!
//! The rules, the same in every list:
//! - Tick All and Untick All act on the rows the filter shows.
//! - The filter hides rows; it never changes a tick. A ticked row that is
//!   hidden is still ticked when the button is pressed.
//! - A list with the filter says under it how many rows are ticked, and
//!   how many of those the filter hides (review of batch 14: no button acts
//!   on rows that can't be seen without the dialog saying so). The line
//!   follows every tick, button and keystroke.
//! - The filter is a view aid of the open dialog: when the dialog opens
//!   again (a refusal, or back from a question) every row is shown and the
//!   field is blank.

use ocs_plugin_api::dialog::{DialogActionResponse, DialogControl, DialogEvent, DialogRow, DialogValue};
use std::collections::HashMap;

pub(super) const TICK_ALL: &str = "TICK_ALL";
pub(super) const UNTICK_ALL: &str = "UNTICK_ALL";
pub(super) const FILTER: &str = "FILTER";

/// A list this long gets the filter field; a shorter one is read at a glance.
pub(super) const FILTER_FROM: usize = 12;

/// The row above a list of ticks: **Tick All**, **Untick All**.
pub(super) fn buttons() -> DialogRow {
    let button = |id: &str, label: &str| DialogControl::Button { id: id.into(), label: label.into(), action: None, align_h: None, width: Some(110.0) };
    DialogRow::new(vec![button(TICK_ALL, "Tick All"), button(UNTICK_ALL, "Untick All")])
}

/// The filter field, for a list of `rows` names (`None` for a short list).
pub(super) fn filter(rows: usize) -> Option<DialogControl> {
    (rows >= FILTER_FROM).then(|| DialogControl::Text { id: FILTER.into(), label: "Show only names with".into(), default: String::new() })
}

/// The id of the line [`status`] under the filter.
pub(super) const STATUS: &str = "TICKED";

/// The line under the filter of a long list: how many rows are ticked, and
/// how many of them the filter hides (`None` for a short list, which has no
/// filter). `on` are the list's ticks as the dialog opens.
pub(super) fn status(on: &[bool]) -> Option<DialogControl> {
    (on.len() >= FILTER_FROM).then(|| DialogControl::Label { id: STATUS.into(), text: status_text(on.iter().filter(|x| **x).count(), on.len(), 0), align_h: None })
}

/// What [`status`] reads: `ticked` of `rows`, `hidden` of the ticked ones
/// not shown by the filter.
fn status_text(ticked: usize, rows: usize, hidden: usize) -> String {
    match hidden {
        0 => format!("{ticked} of {rows} ticked."),
        h if h == ticked => format!("{ticked} of {rows} ticked, none of them shown now. They still count: empty the box above to see them."),
        h => format!("{ticked} of {rows} ticked, {h} of them not shown now. They still count: empty the box above to see them."),
    }
}

/// Whether the filter `typed` shows the row `label`: blank shows all; with
/// `*` or `?` it is a pattern on the whole label; else the label holds the
/// typed letters. Case, and a space written as `_`, are ignored.
pub(super) fn shows(typed: &str, label: &str) -> bool {
    use super::landxml_pick::norm;
    let typed = typed.trim();
    if typed.is_empty() {
        return true;
    }
    if typed.contains(['*', '?']) {
        return super::alignment_edit::wild_match(typed, label);
    }
    norm(label).contains(&norm(typed))
}

/// What goes above the ticks of a list inside a group box (a `none ticked:
/// all` list: user, 2026-12-02, "like every other tick list"): the two
/// buttons and, for a long list, the filter and the count. `scope` goes
/// before each id, so a dialog with two lists has two sets ([`action_in`]
/// answers them).
pub(super) fn head(scope: &str, on: &[bool]) -> Vec<DialogControl> {
    let scoped = |c: DialogControl| match c {
        DialogControl::Button { id, label, action, align_h, width } => DialogControl::Button { id: format!("{scope}{id}"), label, action, align_h, width },
        DialogControl::Text { id, label, default } => DialogControl::Text { id: format!("{scope}{id}"), label, default },
        DialogControl::Label { id, text, align_h } => DialogControl::Label { id: format!("{scope}{id}"), text, align_h },
        other => other,
    };
    let row = buttons();
    let mut out = vec![DialogControl::Row { controls: row.controls.into_iter().map(scoped).collect(), align_h: row.align_h, align_v: row.align_v }];
    out.extend(filter(on.len()).map(scoped));
    out.extend(status(on).map(scoped));
    out
}

/// Answer an event of an open tick list. `rows` are the list's ticks in
/// order, as `(control id, the text the filter reads)`, one per entry of
/// `on`. The ticks as the dialog shows them are kept in `on` (so the dialog,
/// asked for again, is the same). `None` for an event that is not the
/// list's: the caller answers it, or leaves it.
pub(super) fn action(event: &DialogEvent, rows: &[(String, String)], on: &mut [bool]) -> Option<DialogActionResponse> {
    action_in("", event, rows, on)
}

/// [`action`] for the list whose buttons, filter and count have `scope`
/// before their ids ([`head`]).
pub(super) fn action_in(scope: &str, event: &DialogEvent, rows: &[(String, String)], on: &mut [bool]) -> Option<DialogActionResponse> {
    let (tick_all, untick_all, filter, status) = (format!("{scope}{TICK_ALL}"), format!("{scope}{UNTICK_ALL}"), format!("{scope}{FILTER}"), format!("{scope}{STATUS}"));
    let control = event.control_id.as_str();
    for ((id, _), on) in rows.iter().zip(on.iter_mut()) {
        if let Some(DialogValue::Bool(x)) = event.current_values.get(id) {
            *on = *x;
        }
    }
    let typed = match &event.value {
        Some(DialogValue::Text(t)) if control == filter => t.clone(),
        _ => match event.current_values.get(&filter) {
            Some(DialogValue::Text(t)) => t.clone(),
            _ => String::new(),
        },
    };
    let mut out = HashMap::new();
    match control {
        id if id == tick_all || id == untick_all => {
            let to = id == tick_all;
            for ((id, label), on) in rows.iter().zip(on.iter_mut()) {
                if shows(&typed, label) {
                    *on = to;
                    out.insert(id.clone(), DialogValue::Bool(to));
                }
            }
        }
        id if id == filter => {
            for (id, label) in rows {
                out.insert(format!("{id}:visible"), DialogValue::Visible(shows(&typed, label)));
            }
        }
        // A tick of the list itself: only the count changes.
        id if rows.len() >= FILTER_FROM => {
            let at = rows.iter().position(|(row, _)| row == id)?;
            if let Some(DialogValue::Bool(x)) = &event.value {
                on[at] = *x;
            }
        }
        _ => return None,
    }
    if rows.len() >= FILTER_FROM {
        let ticked = on.iter().filter(|x| **x).count();
        let hidden = rows.iter().zip(on.iter()).filter(|((_, label), on)| **on && !shows(&typed, label)).count();
        out.insert(status, DialogValue::Text(status_text(ticked, rows.len(), hidden)));
    }
    Some(DialogActionResponse::UpdateValues(out))
}

/// [`action`] as a command's whole `on_dialog_action`.
pub(super) fn answer(event: &DialogEvent, rows: &[(String, String)], on: &mut [bool]) -> DialogActionResponse {
    action(event, rows, on).unwrap_or(DialogActionResponse::None)
}

/// Test help: the event of a click on `button` (or of typing `typed` in the
/// filter, for [`FILTER`]) in a dialog whose values are `values`.
#[cfg(test)]
pub(super) fn event(control: &str, typed: Option<&str>, values: HashMap<String, DialogValue>) -> DialogEvent {
    DialogEvent {
        control_id: control.into(),
        action: if typed.is_some() { "change".into() } else { "click".into() },
        value: typed.map(|t| DialogValue::Text(t.into())),
        current_values: values,
    }
}

/// Test help: the ids of the list's buttons and filter in `def`, in order.
#[cfg(test)]
pub(super) fn controls(def: &ocs_plugin_api::dialog::DialogDef) -> Vec<String> {
    def.rows
        .iter()
        .flat_map(|r| &r.controls)
        .filter_map(|c| match c {
            DialogControl::Button { id, .. } => Some(id.clone()),
            DialogControl::Text { id, .. } if id == FILTER => Some(id.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(String, String)> {
        ["Main Road", "Main Ramp", "Side_St"].iter().enumerate().map(|(i, n)| (format!("N{i}"), n.to_string())).collect()
    }

    fn updates(r: Option<DialogActionResponse>) -> HashMap<String, DialogValue> {
        match r {
            Some(DialogActionResponse::UpdateValues(m)) => m,
            other => panic!("expected UpdateValues, got {other:?}"),
        }
    }

    /// Tick All and Untick All set every tick in the open dialog and in the
    /// command's own state; nothing is submitted.
    #[test]
    fn tick_all_and_untick_all_set_every_tick() {
        let mut on = vec![false, true, false];
        let m = updates(action(&event(TICK_ALL, None, HashMap::new()), &rows(), &mut on));
        assert_eq!(on, [true; 3]);
        assert_eq!(m.len(), 3);
        assert!((0..3).all(|i| m[&format!("N{i}")] == DialogValue::Bool(true)));
        let m = updates(action(&event(UNTICK_ALL, None, HashMap::new()), &rows(), &mut on));
        assert_eq!(on, [false; 3]);
        assert!((0..3).all(|i| m[&format!("N{i}")] == DialogValue::Bool(false)));
    }

    /// The ticks the user changed by hand since the dialog opened are read
    /// from the event first, and the buttons act only on the rows the
    /// filter shows.
    #[test]
    fn the_buttons_act_on_the_rows_the_filter_shows() {
        let mut on = vec![false; 3];
        let values: HashMap<String, DialogValue> = [("N2".to_string(), DialogValue::Bool(true)), (FILTER.to_string(), DialogValue::Text("main".into()))].into();
        let m = updates(action(&event(UNTICK_ALL, None, values.clone()), &rows(), &mut on));
        assert_eq!(on, [false, false, true], "Side St is hidden: its tick stays");
        assert!(!m.contains_key("N2"));
        let m = updates(action(&event(TICK_ALL, None, values), &rows(), &mut on));
        assert_eq!(on, [true; 3]);
        assert_eq!(m.len(), 2);
    }

    /// Typing in the filter hides the rows it does not match and changes no
    /// tick; blank shows all again.
    #[test]
    fn the_filter_hides_rows_as_it_is_typed() {
        let mut on = vec![true, false, true];
        let m = updates(action(&event(FILTER, Some("ramp"), HashMap::new()), &rows(), &mut on));
        assert_eq!(on, [true, false, true]);
        assert_eq!(m["N0:visible"], DialogValue::Visible(false));
        assert_eq!(m["N1:visible"], DialogValue::Visible(true));
        assert_eq!(m["N2:visible"], DialogValue::Visible(false));
        assert!(m.keys().all(|k| k.ends_with(":visible")));
        let m = updates(action(&event(FILTER, Some(""), HashMap::new()), &rows(), &mut on));
        assert!(m.values().all(|v| *v == DialogValue::Visible(true)));
    }

    #[test]
    fn the_filter_reads_letters_or_a_pattern() {
        assert!(shows("", "Main Road") && shows("  ", "x"));
        assert!(shows("road", "Main Road") && shows("MAIN R", "main_road") && !shows("side", "Main Road"));
        assert!(shows("side st", "Side_St"));
        assert!(shows("M*", "Main Road") && !shows("R*", "Main Road") && shows("*ro?d", "Main Road"));
    }

    /// Another control's event is not the list's.
    #[test]
    fn other_events_are_left_alone() {
        let mut on = vec![false; 3];
        let mut e = event("N1", None, [("N1".to_string(), DialogValue::Bool(true))].into());
        e.action = "toggle".into();
        assert!(action(&e, &rows(), &mut on).is_none());
        assert_eq!(on, [false, true, false], "but the tick is kept");
        assert_eq!(answer(&e, &rows(), &mut on), DialogActionResponse::None);
    }

    /// A long list says how many rows are ticked and how many of those
    /// the filter hides, after every button, keystroke and tick: no button
    /// acts on a row that can't be seen without the dialog saying so.
    #[test]
    fn a_long_list_counts_its_ticks_and_the_hidden_ones() {
        let rows: Vec<(String, String)> = (0..FILTER_FROM).map(|i| (format!("N{i}"), if i < 2 { format!("Ramp {i}") } else { format!("Road {i}") })).collect();
        let mut on = vec![true; FILTER_FROM];
        assert!(status(&on[..FILTER_FROM - 1]).is_none(), "a short list has no filter and no line");
        assert!(matches!(status(&on), Some(DialogControl::Label { id, text, .. }) if id == STATUS && text == "12 of 12 ticked."));
        let said = |m: &HashMap<String, DialogValue>| match &m[STATUS] {
            DialogValue::Text(t) => t.clone(),
            other => panic!("{other:?}"),
        };
        let m = updates(action(&event(FILTER, Some("ramp"), HashMap::new()), &rows, &mut on));
        assert_eq!(said(&m), "12 of 12 ticked, 10 of them not shown now. They still count: empty the box above to see them.");
        let typed: HashMap<String, DialogValue> = [(FILTER.to_string(), DialogValue::Text("ramp".into()))].into();
        let m = updates(action(&event(UNTICK_ALL, None, typed.clone()), &rows, &mut on));
        assert_eq!(said(&m), "10 of 12 ticked, none of them shown now. They still count: empty the box above to see them.");
        // A tick set by hand: only the line changes.
        let mut e = event("N0", None, typed);
        e.action = "toggle".into();
        e.value = Some(DialogValue::Bool(true));
        let m = updates(action(&e, &rows, &mut on));
        assert_eq!(m.len(), 1);
        assert_eq!(said(&m), "11 of 12 ticked, 10 of them not shown now. They still count: empty the box above to see them.");
        let m = updates(action(&event(FILTER, Some(""), HashMap::new()), &rows, &mut on));
        assert_eq!(said(&m), "11 of 12 ticked.");
        let mut e = event("other", None, HashMap::new());
        e.action = "toggle".into();
        assert!(action(&e, &rows, &mut on).is_none(), "not a row of the list");
    }

    #[test]
    fn the_filter_field_is_for_long_lists() {
        assert!(filter(FILTER_FROM - 1).is_none());
        assert!(matches!(filter(FILTER_FROM), Some(DialogControl::Text { id, .. }) if id == FILTER));
        let row = buttons();
        let labels: Vec<&str> = row.controls.iter().filter_map(|c| match c { DialogControl::Button { label, action: None, .. } => Some(label.as_str()), _ => None }).collect();
        assert_eq!(labels, ["Tick All", "Untick All"]);
    }
}
