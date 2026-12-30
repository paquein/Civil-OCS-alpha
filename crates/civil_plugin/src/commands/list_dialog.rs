// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only table dialogs for the lists the Project Browser does not
//! carry in full (batch 14: A14, U4): every point of the project
//! ([`PointListDialog`], List Points) and the profiles with their views
//! ([`ListDialog`], List Profiles). Nothing is changed by them: the one
//! button closes the dialog.

use super::*;
use ocs_plugin_api::dialog::{DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogValue};
use std::collections::HashMap;

/// A read-only table: no row added or removed.
fn table(id: &str, label: Option<&str>, headers: &[&str], rows: Vec<Vec<String>>) -> DialogControl {
    DialogControl::Table { id: id.into(), label: label.map(String::from), headers: headers.iter().map(|h| h.to_string()).collect(), rows, allow_add: false, allow_delete: false }
}

/// One table of a [`ListDialog`]: its heading, columns and rows.
pub(super) struct ListPart {
    pub label: String,
    pub headers: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
}

/// A dialog of one or more read-only tables under one line of text.
pub(super) struct ListDialog {
    command: &'static str,
    title: String,
    note: String,
    parts: Vec<ListPart>,
    closed: bool,
}

impl ListDialog {
    pub(super) fn new(command: &'static str, title: &str, note: String, parts: Vec<ListPart>) -> Self {
        Self { command, title: title.into(), note, parts, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new(self.title.clone()).width(760.0).with_control(DialogControl::InfoText { text: self.note.clone(), align_h: None });
        for (i, part) in self.parts.iter().filter(|p| !p.rows.is_empty()).enumerate() {
            d = d.with_control(table(&format!("list{i}"), Some(&part.label), &part.headers, part.rows.clone()));
        }
        d.submit_label("Close")
    }
}

impl InteractiveCommand for ListDialog {
    fn prompt(&self) -> String {
        format!("{}  {}:", self.command, self.title)
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    /// Close or Cancel: the list only shows.
    fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
        self.closed = true;
        CommandStep::Done
    }
}

/// List Points (U4): every point of the project in a table (number,
/// northing, easting, elevation, description, groups). A long list shows
/// its first [`PointListDialog::CAP`] rows and says so; the **Points** list
/// (a group) and the **Find** field narrow it while the dialog is open.
pub(super) struct PointListDialog {
    points: Vec<civil_engine::points::CogoPoint>,
    /// The groups offered, with their members.
    groups: Vec<(String, std::collections::HashSet<u32>)>,
    /// 0: all points; else `groups[group - 1]`.
    group: usize,
    find: String,
    closed: bool,
}

impl PointListDialog {
    /// Rows in the table: a dialog draws every row it is given.
    pub(super) const CAP: usize = 500;
    const HEADERS: [&'static str; 6] = ["Number", "Northing", "Easting", "Elevation", "Description", "Point groups"];

    pub(super) fn new(store: &civil_engine::points::PointStore) -> Self {
        // A group whose rule does not resolve is left out: the summary
        // printed with the list says why.
        let groups = super::group_pick::names(store).into_iter().filter_map(|g| store.members(&g).ok().map(|m| (g, m.into_iter().collect()))).collect();
        Self { points: store.points.clone(), groups, group: 0, find: String::new(), closed: false }
    }

    /// Whether the Find text takes the point: blank takes all; a number
    /// range (`10-20,25`) takes those numbers; anything else is looked for
    /// in the description and the name, case ignored.
    fn found(&self, p: &civil_engine::points::CogoPoint, range: Option<&[u32]>, text: &str) -> bool {
        match range {
            Some(numbers) => numbers.binary_search(&p.number).is_ok(),
            None => text.is_empty() || p.desc.to_lowercase().contains(text) || p.name.as_deref().is_some_and(|n| n.to_lowercase().contains(text)),
        }
    }

    /// The rows shown, and how many points the list and the Find field
    /// leave (the rows are its first [`Self::CAP`]).
    fn rows(&self) -> (Vec<Vec<String>>, usize) {
        let text = self.find.trim().to_lowercase();
        let range = (!text.is_empty()).then(|| civil_engine::points::parse_range(&text).ok()).flatten();
        let members = self.group.checked_sub(1).and_then(|i| self.groups.get(i)).map(|g| &g.1);
        let mut total = 0;
        let mut rows = Vec::new();
        for p in &self.points {
            if members.is_some_and(|m| !m.contains(&p.number)) || !self.found(p, range.as_deref(), &text) {
                continue;
            }
            total += 1;
            if rows.len() < Self::CAP {
                let groups: Vec<&str> = self.groups.iter().filter(|g| g.1.contains(&p.number)).map(|g| g.0.as_str()).collect();
                rows.push(vec![
                    p.name.as_ref().map_or_else(|| p.number.to_string(), |n| format!("{} ({n})", p.number)),
                    format!("{:.3}", p.northing),
                    format!("{:.3}", p.easting),
                    p.elevation.map_or(String::new(), |z| format!("{z:.3}")),
                    p.desc.clone(),
                    groups.join(", "),
                ]);
            }
        }
        (rows, total)
    }

    /// The line above the table: how many points, and when the table is
    /// cut, how many rows it shows and how to see fewer.
    fn note(shown: usize, total: usize, all: usize) -> String {
        let of = if total == all { format!("{all} point{}", if all == 1 { "" } else { "s" }) } else { format!("{total} of {all} points") };
        if shown < total {
            format!("{of}; the first {shown} are shown. Choose a point group or type in Find to see fewer.")
        } else {
            format!("{of}.")
        }
    }

    fn dialog(&self) -> DialogDef {
        let (rows, total) = self.rows();
        DialogDef::new("List Points")
            .width(820.0)
            .with_control(DialogControl::Label { id: "note".into(), text: Self::note(rows.len(), total, self.points.len()), align_h: None })
            .with_control(DialogControl::Choice {
                id: "show".into(),
                label: "Points".into(),
                options: std::iter::once(super::group_pick::ALL_POINTS.to_string()).chain(self.groups.iter().map(|g| g.0.clone())).collect(),
                default_index: self.group,
            })
            .with_control(DialogControl::Text { id: "find".into(), label: "Find (numbers such as 10-20,25, or part of a description)".into(), default: self.find.clone() })
            .with_control(table("list", None, &Self::HEADERS, rows))
            .submit_label("Close")
    }
}

impl InteractiveCommand for PointListDialog {
    fn prompt(&self) -> String {
        "RD_POINTLIST  List Points:".into()
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    /// The group list or the Find field changed: the table and the line
    /// above it follow, in the open dialog.
    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if self.closed || event.action != "change" || !["show", "find"].contains(&event.control_id.as_str()) {
            return DialogActionResponse::None;
        }
        let mut values = event.current_values;
        if let Some(v) = event.value {
            values.insert(event.control_id, v);
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("show") {
            if *index <= self.groups.len() {
                self.group = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("find") {
            self.find = t.clone();
        }
        let (rows, total) = self.rows();
        let note = Self::note(rows.len(), total, self.points.len());
        DialogActionResponse::UpdateValues(HashMap::from([("note".to_string(), DialogValue::Text(note)), ("list".to_string(), DialogValue::Table(rows))]))
    }
    /// Close or Cancel: the list only shows.
    fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
        self.closed = true;
        CommandStep::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::points::{CogoPoint, PointGroup, PointStore};

    fn store(n: u32) -> PointStore {
        let points = (1..=n)
            .map(|i| CogoPoint { number: i, name: None, northing: 100.0 + i as f64, easting: 200.5, elevation: (i % 2 == 0).then_some(10.0 + i as f64), desc: if i % 3 == 0 { "EP left".into() } else { "TOPO".into() }, layer: None })
            .collect();
        let groups = vec![
            PointGroup { name: "Edge".into(), points: vec![3, 6], ..Default::default() },
            PointGroup { name: "Low".into(), points: vec![1, 2, 3], ..Default::default() },
            PointGroup { name: civil_engine::points::ALL_POINTS_GROUP.into(), ..Default::default() },
        ];
        PointStore { points, groups, ..Default::default() }
    }

    fn parts(def: &DialogDef) -> (String, Vec<String>, Vec<String>, Vec<Vec<String>>) {
        let (mut note, mut options, mut headers, mut rows) = (String::new(), Vec::new(), Vec::new(), Vec::new());
        for c in def.rows.iter().flat_map(|r| &r.controls) {
            match c {
                DialogControl::Label { text, .. } => note = text.clone(),
                DialogControl::Choice { options: o, .. } => options = o.clone(),
                DialogControl::Table { headers: h, rows: r, allow_add, allow_delete, .. } => {
                    assert!(!allow_add && !allow_delete, "read-only");
                    (headers, rows) = (h.clone(), r.clone());
                }
                _ => {}
            }
        }
        (note, options, headers, rows)
    }

    fn change(d: &mut PointListDialog, id: &str, value: DialogValue) -> (String, Vec<Vec<String>>) {
        let e = DialogEvent { control_id: id.into(), action: "change".into(), value: Some(value), current_values: HashMap::new() };
        match d.on_dialog_action(e) {
            DialogActionResponse::UpdateValues(mut m) => match (m.remove("note"), m.remove("list")) {
                (Some(DialogValue::Text(n)), Some(DialogValue::Table(r))) => (n, r),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    /// Every point is a row: number, northing, easting, elevation,
    /// description and its groups; Close ends the command.
    #[test]
    fn list_points_is_a_table_of_every_point() {
        let mut d = PointListDialog::new(&store(6));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("List Points", "Close"));
        let (note, options, headers, rows) = parts(&def);
        assert_eq!(note, "6 points.");
        assert_eq!(options, ["All points", "Edge", "Low"], "the groups, the built-in one as All points");
        assert_eq!(headers, ["Number", "Northing", "Easting", "Elevation", "Description", "Point groups"]);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0], ["1", "101.000", "200.500", "", "TOPO", "Low"]);
        assert_eq!(rows[2], ["3", "103.000", "200.500", "", "EP left", "Edge, Low"]);
        assert_eq!(rows[5], ["6", "106.000", "200.500", "16.000", "EP left", "Edge"]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(HashMap::new())), CommandStep::Done));
        assert!(d.modal_dialog().is_none() && matches!(d.on_enter(), CommandStep::Done));
    }

    /// Above the cap the line says how many rows are shown and how to
    /// narrow them; the group list and Find narrow the open table.
    #[test]
    fn a_long_list_is_cut_and_narrowed_in_the_open_dialog() {
        let n = PointListDialog::CAP as u32 + 40;
        let mut d = PointListDialog::new(&store(n));
        let (note, _, _, rows) = parts(&d.modal_dialog().unwrap());
        assert_eq!(rows.len(), PointListDialog::CAP);
        assert_eq!(note, format!("{n} points; the first {} are shown. Choose a point group or type in Find to see fewer.", PointListDialog::CAP));
        // A group.
        let (note, rows) = change(&mut d, "show", DialogValue::Choice { index: 2, text: "Low".into() });
        assert_eq!((note.as_str(), rows.len()), (format!("3 of {n} points.").as_str(), 3));
        // Find within it: a description, then numbers.
        let (note, rows) = change(&mut d, "find", DialogValue::Text("ep".into()));
        assert_eq!((note.as_str(), rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>()), (format!("1 of {n} points.").as_str(), vec!["3"]));
        let (_, rows) = change(&mut d, "show", DialogValue::Choice { index: 0, text: String::new() });
        assert_eq!(rows.len(), (n / 3) as usize, "every EP");
        let (note, rows) = change(&mut d, "find", DialogValue::Text("2-4, 9".into()));
        assert_eq!((note.as_str(), rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>()), (format!("4 of {n} points.").as_str(), vec!["2", "3", "4", "9"]));
        // The dialog asked for again is the same; another control is not the list's.
        assert_eq!(parts(&d.modal_dialog().unwrap()).3.len(), 4);
        let e = DialogEvent { control_id: "list".into(), action: "change".into(), value: None, current_values: HashMap::new() };
        assert_eq!(d.on_dialog_action(e), DialogActionResponse::None);
    }

    #[test]
    fn a_list_dialog_shows_its_tables_and_closes() {
        let parts = vec![
            ListPart { label: "Profiles".into(), headers: vec!["Alignment", "Profile"], rows: vec![vec!["Main".into(), "FG".into()]] },
            ListPart { label: "Profile views".into(), headers: vec!["View"], rows: Vec::new() },
        ];
        let mut d = ListDialog::new("RD_PROFILELIST", "List Profiles", "1 profile, no profile views.".into(), parts);
        let def = d.modal_dialog().unwrap();
        let tables: Vec<_> = def.rows.iter().flat_map(|r| &r.controls).filter_map(|c| match c { DialogControl::Table { label, rows, allow_add, allow_delete, .. } => Some((label.clone(), rows.len(), *allow_add || *allow_delete)), _ => None }).collect();
        assert_eq!(tables, [(Some("Profiles".to_string()), 1, false)], "an empty table is left out");
        assert_eq!(def.submit_label, "Close");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
