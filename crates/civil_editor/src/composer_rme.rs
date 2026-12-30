// SPDX-License-Identifier: GPL-3.0-only
//! The Properties window's **RME item** box (SPEC F5, decision 13): a
//! shape, a link or a point of the subassembly carries the RME codes it is
//! measured for (`CON-19`; several with commas). There is no measure to
//! choose: the corridor works out everything the element has and Export to
//! RME sends it all.
//!
//! **The box is a search over RME's own items** (U8): nobody knows the
//! codes by heart. While it has the focus, RME's items are listed under it
//! (code, description, unit, category), narrowed by what is typed, in any
//! of those columns; a click on a row takes its code. The word after the
//! last comma is the one being searched, so several items stay possible.
//! The items come from RME's database, read-only (`composer_rme_items.rs`).
//! With no database the box is the typed box it was, and says where it
//! looked. A code RME does not have is kept, with a warning: RME's list is
//! a help, not a gate.
//!
//! Under the box, each code shows the element's per-metre rates as the
//! bones place it now (`0.325 m³/m · 6.50 m²/m · 0.050 m thick`), while it
//! is being typed. The codes are taken on Enter, when the box is left, or
//! by a click in the list, as one Undo step.

use civil_engine::corridor::RmeKind;
use civil_engine::subassembly::{codes_text, parse_rme_codes};
use eframe::egui::{self, RichText};

use super::ComposerApp;
use crate::control::{self, Kind, Named as _};
use crate::theme;

#[path = "composer_rme_items.rs"]
mod items;
pub(super) use items::RmeItems;

/// The box while it is typed in: whose it is, the codes it started from
/// and the text so far.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RmeBox {
    key: String,
    stored: String,
    text: String,
    /// The pointer was over the item list on the last frame.
    over_list: bool,
    /// The box lost the focus to a press on the list: the list stays, and
    /// the typed text is not taken, until a row is clicked or the pointer
    /// leaves the list.
    picking: bool,
}

/// How tall the item list gets before it scrolls.
const LIST_HEIGHT: f32 = 150.0;

/// What the box says an empty element is measured as.
fn hint(kind: RmeKind) -> &'static str {
    match kind {
        RmeKind::Shape => "Sends its volume, area, width, thickness and length.",
        RmeKind::Link => "Sends its area, width and length (sod, topsoil).",
        RmeKind::Point => "Sends the length of its line (curb, fence).",
    }
}

/// What a coded element cannot measure, said under its rates. A point has
/// a length and nothing else, and Civil-OCS does not know RME's units
/// (SPEC F5 decision 2), so every coded point says it: an item RME pays by
/// area or weight (sod, a walk, asphalt) arrives from a point with no area
/// and comes in as 0. `None` for a shape or a link (they send the area),
/// and while no code is typed (the box's own hint says what a point sends).
pub(super) fn shape_needed(kind: RmeKind, codes: &[String]) -> Option<&'static str> {
    (kind == RmeKind::Point && !codes.is_empty())
        .then_some("A point sends a length only. If RME pays this item by area or weight (m\u{b2}, tonne), put the code on a shape or a link: from a point it arrives as 0.")
}

/// The word being typed: what follows the last comma (or semicolon).
fn last_word(text: &str) -> &str {
    text.rsplit([',', ';']).next().unwrap_or(text).trim()
}

/// The box's text with the word being typed replaced by `code`: the codes
/// before it stay, and a code already there is not written twice.
fn with_pick(text: &str, code: &str) -> String {
    let before = match text.rfind([',', ';']) {
        Some(at) => &text[..at],
        None => "",
    };
    let mut codes = parse_rme_codes(before);
    codes.push(code.to_owned());
    codes_text(&parse_rme_codes(&codes_text(&codes)))
}

/// What is said under the box about a typed code that RME's list does not
/// have. `None` when it has it, or when there is no list to judge by.
pub(super) fn unknown_code(items: &RmeItems, code: &str) -> Option<String> {
    let source = items.source.as_ref()?;
    if items.find(code).is_some() {
        return None;
    }
    let file = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Some(format!("'{code}' is not an item in RME ({file}). It is kept as typed; check the code, or add the item in RME."))
}

/// The list of RME items under the box: one row per item, the code first.
/// A clicked row's code goes to `picked`. Returns whether the pointer is
/// over the list.
fn item_list(ui: &mut egui::Ui, found: &[&items::RmeItem], picked: &mut Option<String>) -> bool {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::same(3));
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if found.is_empty() {
            ui.label(RichText::new("No RME item matches. A code typed in full is kept.").size(theme::font::TINY).color(theme::TEXT_DIM));
            return;
        }
        // A row's height without the spacing between rows: a label's text
        // and padding, and never less than a control is tall.
        let row = (theme::font::SMALL + 2.0 * ui.spacing().button_padding.y).max(ui.spacing().interact_size.y);
        egui::ScrollArea::vertical().id_salt("composer-rme-items").max_height(LIST_HEIGHT).auto_shrink([false, true]).show_rows(ui, row, found.len(), |ui, rows| {
            // One line per item: the rest is on hover.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for item in &found[rows] {
                let about = item.about();
                let text = if about.is_empty() { item.code.clone() } else { format!("{}  {about}", item.code) };
                let r = ui.selectable_label(false, RichText::new(&text).size(theme::font::SMALL)).on_hover_text(&text).named(&format!("RME item: {}", item.code));
                if r.clicked() {
                    *picked = Some(item.code.clone());
                }
            }
        });
    });
    ui.rect_contains_pointer(shown.response.rect)
}

/// The RME row of a Properties panel: the box, RME's items to pick from
/// while it has the focus and, under it, the rates of each code. `key`
/// names the element (`shape:1`), `stored` are its codes in the file,
/// `rate` its per-metre rates now (`None`: it needs a ground), `items`
/// RME's own list. Returns the new codes when the box was committed with a
/// change.
pub(super) fn rme_field(ui: &mut egui::Ui, state: &mut Option<RmeBox>, items: &RmeItems, key: &str, stored: &[String], rate: Option<&str>, kind: RmeKind) -> Option<Vec<String>> {
    let stored_text = codes_text(stored);
    let mut b = match state.take() {
        Some(b) if b.key == key && b.stored == stored_text => b,
        _ => RmeBox { key: key.to_owned(), stored: stored_text.clone(), text: stored_text, over_list: false, picking: false },
    };
    let (mut lost, mut focused) = (false, false);
    ui.horizontal(|ui| {
        ui.label(RichText::new("RME item").size(theme::font::SMALL).color(theme::TEXT_DIM))
            .on_hover_text("The estimate item in RME this is measured for. Export to RME (Output tab) sends the quantities.");
        let hint_text = if items.found() { "search RME's items" } else { "CON-19" };
        let r = ui.add(egui::TextEdit::singleline(&mut b.text).hint_text(hint_text).desired_width(126.0));
        let r = control::seen_value(r, "RME item", Kind::Field, || b.text.clone());
        (lost, focused) = (r.lost_focus(), r.has_focus());
    });

    // A press on the list takes the focus from the box before the click on
    // a row is known: the typed text is not taken then (it may be half a
    // word), the list stays, and the click's row decides. Enter always
    // takes what is typed.
    let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
    if lost && b.over_list && !enter {
        b.picking = true;
    }
    let mut commit = lost && !b.picking;
    let mut picked = None;
    b.over_list = false;
    if items.found() && (focused || b.picking) {
        let found = items.search(last_word(&b.text));
        b.over_list = item_list(ui, &found, &mut picked);
    }
    if let Some(code) = &picked {
        b.text = with_pick(&b.text, code);
        b.picking = false;
        commit = true;
    } else if b.picking && !b.over_list && !lost {
        // The pointer left the list with no row clicked: the box was left.
        b.picking = false;
        commit = true;
    }

    let typed = parse_rme_codes(&b.text);
    if typed.is_empty() {
        let how = if items.found() {
            format!("Click the box to pick from RME's {} items, or type to search them by code, description, unit or category; a comma adds another.", items.items.len())
        } else {
            "Type the RME item's code (several with commas).".to_owned()
        };
        ui.label(RichText::new(format!("{how} {}", hint(kind))).size(theme::font::TINY).color(theme::TEXT_DIM));
    } else {
        let rate = rate.unwrap_or("needs a ground to measure");
        for code in &typed {
            ui.label(RichText::new(format!("{code}: {rate}")).size(theme::font::TINY));
            if let Some(item) = items.find(code).filter(|item| !item.about().is_empty()) {
                ui.label(RichText::new(item.about()).size(theme::font::TINY).color(theme::TEXT_DIM));
            } else if let Some(warning) = unknown_code(items, code).filter(|_| !focused && !b.picking) {
                // Not while it is being typed: half a code is not a wrong one.
                ui.label(RichText::new(warning).size(theme::font::TINY).color(theme::WARNING));
            }
        }
        if let Some(note) = shape_needed(kind, &typed) {
            ui.label(RichText::new(note).size(theme::font::TINY).color(theme::TEXT_DIM));
        }
    }
    if !items.found() && !items.looked.is_empty() {
        let mut text = format!("RME's item list was not found, so the code is typed. Looked in: {}.", items.looked_text());
        if let Some(settings) = &items.settings {
            text.push_str(&format!(" Name RME's database in the RME_DB variable, or as \"rme_db\" in {}; then Refresh.", settings.display()));
        }
        ui.label(RichText::new(text).size(theme::font::TINY).color(theme::TEXT_DIM));
    }
    let changed = commit && typed != stored;
    *state = Some(b);
    changed.then_some(typed)
}

impl ComposerApp {
    /// Read RME's item list again (at start and on Refresh). A test never
    /// looks on the machine it runs on: its list is the one it sets.
    pub(super) fn rme_items_refresh(&mut self) {
        if !cfg!(test) {
            self.rme_items = RmeItems::find_on_this_machine();
        }
    }

    /// Give a shape or link (by number, from 1) or a point (by name) its
    /// RME codes, as one Undo step.
    pub(super) fn set_rme(&mut self, kind: RmeKind, number: usize, name: &str, codes: &[String]) {
        let Some(doc) = &self.open else { return };
        let what = match kind {
            RmeKind::Shape => format!("Shape '{}'", doc.sub.shapes.get(number.wrapping_sub(1)).map(|s| s.name.clone()).unwrap_or_default()),
            RmeKind::Link => format!("Link {number}"),
            RmeKind::Point => format!("Point '{name}'"),
        };
        let mut done = if codes.is_empty() { format!("{what} is no longer measured for RME.") } else { format!("{what} is measured for RME item {}.", codes.join(", ")) };
        // A code RME does not have is a warning, not a refusal.
        let unknown: Vec<&str> = codes.iter().filter(|code| unknown_code(&self.rme_items, code).is_some()).map(String::as_str).collect();
        if !unknown.is_empty() {
            done.push_str(&format!(" Not in RME's item list: {}.", unknown.join(", ")));
        }
        let result = doc.sub.set_rme(kind, number, name, codes);
        self.rme_box = None;
        self.apply_point_edit(result, done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;

    /// RME's list from a database the test writes.
    fn sample_items(dir: &TempDir) -> RmeItems {
        let db = dir.join("rme.db");
        items::tests::sample_db(&db);
        RmeItems::from_candidates(&[db])
    }

    #[test]
    fn the_box_keeps_what_is_typed_and_commits_only_a_change() {
        // Nothing drawn: the function is driven through a headless egui pass.
        let ctx = egui::Context::default();
        let none = RmeItems::default();
        let mut state = None;
        let mut out = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            out = rme_field(ui, &mut state, &none, "shape:1", &["CON-19".to_owned()], Some("0.325 m\u{b3}/m"), RmeKind::Shape);
        });
        output.textures_delta.clear();
        assert_eq!(out, None, "no focus lost with a change: nothing to commit");
        assert_eq!(state.as_ref().map(|b| b.text.as_str()), Some("CON-19"));
        // Another element's box starts from that element's codes.
        let mut output = ctx.run_ui(Default::default(), |ui| {
            rme_field(ui, &mut state, &none, "link:2", &[], None, RmeKind::Link);
        });
        output.textures_delta.clear();
        assert_eq!(state.as_ref().map(|b| (b.key.as_str(), b.text.as_str())), Some(("link:2", "")));
    }

    /// RME import notes 5.1: an area item coded on a point reaches RME with
    /// no area. The composer cannot know the item's unit, so a coded point
    /// always says what it lacks; a shape, a link and an empty box do not.
    #[test]
    fn a_coded_point_says_an_area_item_needs_a_shape_or_a_link() {
        let sod = ["LAN-3".to_owned()];
        let note = shape_needed(RmeKind::Point, &sod).expect("a coded point says it");
        assert!(note.contains("length only") && note.contains("shape or a link") && note.contains("m\u{b2}"), "{note}");
        assert_eq!(shape_needed(RmeKind::Point, &[]), None);
        assert_eq!(shape_needed(RmeKind::Shape, &sod), None);
        assert_eq!(shape_needed(RmeKind::Link, &sod), None);
        // And the panel draws it (a headless pass: it must not panic).
        let ctx = egui::Context::default();
        let mut state = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            rme_field(ui, &mut state, &RmeItems::default(), "point:E", &sod, Some("1 m/m"), RmeKind::Point);
        });
        output.textures_delta.clear();
    }

    /// U8: a click in the list replaces the word being typed and leaves
    /// the codes before it; the same code is not written twice.
    #[test]
    fn a_pick_replaces_the_word_being_typed_and_keeps_the_codes_before_it() {
        assert_eq!(last_word("CON-19, cur"), "cur");
        assert_eq!(last_word("curb and"), "curb and");
        assert_eq!(last_word("CON-19,"), "", "after a comma: the whole list again");
        assert_eq!(last_word("a; b"), "b");
        assert_eq!(with_pick("cur", "CON-10"), "CON-10");
        assert_eq!(with_pick("CON-19, cur", "CON-10"), "CON-19, CON-10");
        assert_eq!(with_pick("CON-19, LAN-3,", "PAV-9"), "CON-19, LAN-3, PAV-9");
        assert_eq!(with_pick("CON-10, con", "CON-10"), "CON-10", "picked again: once");
        assert_eq!(with_pick("", "CON-2"), "CON-2");
    }

    /// U8: a code RME does not have warns and is kept; with no list there
    /// is nothing to judge by, so nothing is said.
    #[test]
    fn a_code_not_in_rme_warns_and_is_not_refused() {
        let dir = TempDir::new("composer-rme-warn");
        let items = sample_items(&dir);
        assert_eq!(unknown_code(&items, "con-10"), None, "any case");
        let warning = unknown_code(&items, "XYZ-1").expect("not in the list");
        assert!(warning.starts_with("'XYZ-1' is not an item in RME (rme.db). It is kept"), "{warning}");
        assert_eq!(unknown_code(&RmeItems::default(), "XYZ-1"), None);
    }

    /// U8: with RME's list the box lists the items while a pick is going
    /// on, and takes what is typed when the pointer is not on the list;
    /// without it the box is the typed one and says where it looked.
    #[test]
    fn the_box_draws_the_list_with_a_database_and_falls_back_without() {
        let dir = TempDir::new("composer-rme-list");
        let items = sample_items(&dir);
        let ctx = egui::Context::default();
        // A pick in progress (the box lost the focus to the list), with a
        // code RME does not have typed after a stored one. No pointer is on the list in a
        // headless pass, so the box counts as left: the text is taken.
        let stored = ["CON-2".to_owned()];
        let mut state = Some(RmeBox { key: "shape:1".into(), stored: "CON-2".into(), text: "CON-2, XYZ-1".into(), over_list: true, picking: true });
        let mut out = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            out = rme_field(ui, &mut state, &items, "shape:1", &stored, None, RmeKind::Shape);
        });
        output.textures_delta.clear();
        assert_eq!(out, Some(vec!["CON-2".to_owned(), "XYZ-1".to_owned()]), "a code RME does not have is still taken");
        assert_eq!(state.as_ref().map(|b| (b.picking, b.over_list)), Some((false, false)));
        // The empty box with a list, and the fallback with the places.
        let mut state = None;
        let missing = RmeItems { source: None, items: Vec::new(), looked: vec![(dir.join("none.db"), "not there".into())], settings: Some(dir.join("civil-composer.json")) };
        assert!(missing.looked_text().ends_with("none.db (not there)"));
        for list in [&items, &missing] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                assert_eq!(rme_field(ui, &mut state, list, "link:1", &[], None, RmeKind::Link), None);
            });
            output.textures_delta.clear();
        }
    }
}
