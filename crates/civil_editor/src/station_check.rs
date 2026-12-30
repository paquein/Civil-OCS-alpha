// SPDX-License-Identifier: GPL-3.0-only
//! The profile window's Station checker: a list of stations, typed one per
//! row or pasted from a spreadsheet, each showing the existing ground's
//! elevation, the design profile's elevation and its grade there.
//!
//! - **Stations** are displayed stations (station equations applied), as the
//!   PVI table shows them. They are turned into internal stations with the
//!   alignment's `station_to_internal` before the design profile is asked,
//!   so a start station other than 0+000 and station equations are honoured.
//!   A station inside a station equation's gap does not exist on the
//!   alignment and shows "—".
//! - **EG** is the ground line the window draws (the alignment's first
//!   surface profile, re-sampled along unsaved plan edits when the window
//!   follows them), read in displayed stations between its samples. Gaps
//!   between its runs and stations past its ends show "—".
//! - **FG** is the design profile being edited, from the live editing
//!   session, so unsaved edits count and the values move with the PVIs.
//! - **FG slope** is the grade at the station (the parabola's derivative in a
//!   vertical curve), in percent. At a PVI with no vertical curve the grade
//!   is undefined; the checker shows the grade *ahead* and says so in the
//!   Note column with the grade behind. At the profile's last PVI it shows
//!   the grade behind (there is none ahead).
//!
//! The list is kept per alignment in `<project>/profile-checks/<alignment>.json`
//! and written after every change.

use std::path::PathBuf;

use civil_engine::alignment::Alignment;
use civil_engine::format::format_station;
use civil_engine::profile::{Element, Profile, Pvi};
use civil_engine::project::Project;
use civil_engine::view::ProfileLine;
use eframe::egui::{self, vec2, RichText};
use serde_json::{json, Value};

use crate::control::{self, Kind};
use crate::theme;

/// A typed station within this of a PVI (internal metres) is at the PVI:
/// half the last displayed decimal of a station.
const PVI_TOLERANCE: f64 = 0.005;

/// The headings of the copied text and the control table.
pub const HEADINGS: [&str; 5] = ["Station", "EG elev", "FG elev", "FG slope (%)", "Note"];

/// Read a station as typed: `1+020.50`, `1020.5`, `0+000`, with a decimal
/// comma accepted (`1020,5`, `1+020,50`). `None` for anything else.
pub fn parse_station(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    if t.is_empty() {
        return None;
    }
    let (negative, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, t.as_str()),
    };
    let number = |s: &str| {
        let s = s.trim();
        // Plain digits and one point only: "1e3", "inf" and "nan" parse as
        // f64 but are not stations someone typed.
        let ok = !s.is_empty()
            && s.chars().all(|c| c.is_ascii_digit() || c == '.')
            && s.chars().filter(|&c| c == '.').count() <= 1
            && s.chars().any(|c| c.is_ascii_digit());
        if ok {
            s.parse::<f64>().ok()
        } else {
            None
        }
    };
    let value = match body.split_once('+') {
        Some((km, m)) => {
            let km = number(km)?;
            if km.fract() != 0.0 {
                return None;
            }
            number(m)? + km * 1000.0
        }
        None => number(body)?,
    };
    let value = if negative { -value } else { value };
    value.is_finite().then_some(value)
}

/// The cells of one pasted line: split at tabs (a spreadsheet's copy), else
/// at semicolons, else at commas, unless the whole line already reads as one
/// station with a decimal comma (`1020,5`).
fn cells(line: &str) -> Vec<&str> {
    if line.contains('\t') {
        line.split('\t').collect()
    } else if line.contains(';') {
        line.split(';').collect()
    } else if parse_station(line).is_some() {
        vec![line]
    } else {
        line.split(',').collect()
    }
}

/// What a paste read: one station per line that has one, and how many
/// non-blank lines had none (headings, notes).
#[derive(Debug, Clone, PartialEq)]
pub struct Pasted {
    pub stations: Vec<f64>,
    pub skipped: usize,
}

/// Read pasted text: each line's first cell that reads as a station. Blank
/// lines are ignored; a line with no station (a heading row) is skipped and
/// counted.
pub fn parse_paste(text: &str) -> Pasted {
    let mut stations = Vec::new();
    let mut skipped = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match cells(line).into_iter().find_map(|cell| parse_station(cell.trim().trim_matches('"'))) {
            Some(station) => stations.push(station),
            None => skipped += 1,
        }
    }
    Pasted { stations, skipped }
}

/// The design profile the checker reads: its PVIs in internal stations and
/// the profile they build.
pub struct Design {
    pub pvis: Vec<Pvi>,
    pub profile: Profile,
}

/// What the values are read from: the ground line drawn (displayed
/// stations), the design being edited (internal stations) and the
/// alignment, which maps displayed stations to internal ones.
pub struct Sources<'a> {
    pub ground: Option<&'a ProfileLine>,
    pub design: Option<&'a Design>,
    pub geometry: Option<&'a Alignment>,
}

/// One row's values; `None` where the station is outside what a profile
/// covers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Values {
    pub eg: Option<f64>,
    pub fg: Option<f64>,
    /// A fraction (0.02 is 2 %).
    pub slope: Option<f64>,
    pub note: String,
}

/// The ground line's elevation at displayed `station`, read linearly between
/// its samples. A station between two runs (a gap) or past the ends has none.
pub fn line_elevation(line: &ProfileLine, station: f64) -> Option<f64> {
    const TOL: f64 = 1e-6;
    for run in &line.runs {
        if let [(s, z)] = run.as_slice() {
            if (station - s).abs() <= TOL {
                return Some(*z);
            }
        }
        for w in run.windows(2) {
            let ((s0, z0), (s1, z1)) = (w[0], w[1]);
            if s1 > s0 && station >= s0 - TOL && station <= s1 + TOL {
                let t = ((station - s0) / (s1 - s0)).clamp(0.0, 1.0);
                return Some(z0 + (z1 - z0) * t);
            }
        }
    }
    None
}

/// The values at displayed `station`.
pub fn evaluate(sources: &Sources, station: f64) -> Values {
    let mut values = Values::default();
    if let Some(a) = sources.geometry {
        if a.in_equation_gap(station) {
            values.note = "In a station equation's gap: not on the alignment".to_owned();
            return values;
        }
    }
    values.eg = sources.ground.and_then(|line| line_elevation(line, station));
    let Some(design) = sources.design else { return values };
    let internal = sources.geometry.map_or(station, |a| a.station_to_internal(station));
    let profile = &design.profile;
    values.fg = profile.elevation_at(internal);
    if values.fg.is_none() {
        return values;
    }
    values.slope = profile.grade_at(internal);
    let pvis = &design.pvis;
    let last = pvis.len().saturating_sub(1);
    let grade = |i: usize| (pvis[i + 1].elevation - pvis[i].elevation) / (pvis[i + 1].station - pvis[i].station);
    // The PVI whose vertical curve a PVI index has, and the PVI whose
    // curve contains the station (strictly inside it).
    let has_curve = |i: usize| {
        profile.elements.iter().any(|e| matches!(e, Element::Parabola { pvi, .. } if (pvi.0 - pvis[i].station).abs() < 1e-9))
    };
    let in_curve = profile.elements.iter().find_map(|e| match e {
        Element::Parabola { pvi, .. } => {
            let (a, b) = e.range();
            (internal > a + 1e-9 && internal < b - 1e-9).then_some(pvi.0)
        }
        _ => None,
    });
    // At a PVI with no curve the grade jumps: show the one ahead.
    if let Some(i) = pvis.iter().position(|p| (p.station - internal).abs() <= PVI_TOLERANCE) {
        let number = i + 1;
        if i == last && last > 0 {
            values.slope = Some(grade(last - 1));
            values.note = format!("PVI {number} (end): grade behind");
        } else if i == 0 {
            values.slope = Some(grade(0));
            values.note = format!("PVI {number} (start)");
        } else if !has_curve(i) {
            values.slope = Some(grade(i));
            values.note = format!("PVI {number}: grade ahead (behind {:.2}%)", grade(i - 1) * 100.0);
        } else {
            values.note = format!("PVI {number}, in its curve");
        }
        return values;
    }
    if let Some(at) = in_curve {
        if let Some(i) = pvis.iter().position(|p| (p.station - at).abs() < 1e-9) {
            values.note = format!("In PVI {}'s curve", i + 1);
        }
    }
    values
}

fn elevation_text(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |v| format!("{v:.3}"))
}

fn slope_text(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |g| format!("{:.2}", g * 100.0))
}

/// The table as tab-separated text, headings first, for a spreadsheet:
/// stations as the window shows them, and an empty cell where the window
/// shows "—" so the column stays numeric.
pub fn copy_text(stations: &[f64], sources: &Sources) -> String {
    let mut out = HEADINGS.join("\t");
    out.push('\n');
    for &station in stations {
        let v = evaluate(sources, station);
        let num = |x: Option<f64>, d: usize| x.map_or_else(String::new, |x| format!("{x:.d$}"));
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            format_station(station, 2),
            num(v.eg, 3),
            num(v.fg, 3),
            num(v.slope.map(|g| g * 100.0), 2),
            v.note
        ));
    }
    out
}

/// Where an alignment's station list is kept.
pub fn path(project: &Project, alignment: &str) -> PathBuf {
    project.dir.join("profile-checks").join(format!("{}.json", civil_engine::names::file_stem(alignment)))
}

/// The alignment's saved station list: empty when there is none; an error
/// naming the file when it can't be read.
pub fn load(project: &Project, alignment: &str) -> Result<Vec<f64>, String> {
    let file = path(project, alignment);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot read {}: {e}", file.display())),
    };
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
    let list = value
        .get("stations")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Cannot read {}: no station list", file.display()))?;
    Ok(list.iter().filter_map(Value::as_f64).filter(|s| s.is_finite()).collect())
}

/// Write the alignment's station list.
pub fn save(project: &Project, alignment: &str, stations: &[f64]) -> Result<(), String> {
    let file = path(project, alignment);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot write {}: {e}", file.display()))?;
    }
    let text = serde_json::to_string_pretty(&json!({ "alignment": alignment, "stations": stations }))
        .map_err(|e| e.to_string())?;
    civil_engine::project::write_atomic(&file, text)
}

/// The checker's state: the stations and their edit texts, the new-station
/// row and the last message.
pub struct StationChecker {
    alignment: String,
    stations: Vec<f64>,
    /// One edit buffer per row; put back to the station's text when an edit
    /// is refused or another row changes.
    texts: Vec<String>,
    new_text: String,
    /// The last paste's report, or why something was refused.
    note: Option<String>,
    /// The Paste button asked for the clipboard; the next paste event is
    /// the checker's whatever has focus.
    paste_armed: bool,
    /// Give the new-station field the keyboard on the next frame.
    focus_new: bool,
    /// Where the last frame drew the rows, for a Ctrl+V over them.
    area: Option<egui::Rect>,
}

impl StationChecker {
    /// The alignment's saved list, or an empty one with the reason when the
    /// file can't be read (it is replaced at the next change).
    pub fn open(project: &Project, alignment: &str) -> Self {
        let (stations, note) = match load(project, alignment) {
            Ok(stations) => (stations, None),
            Err(error) => (Vec::new(), Some(format!("{error}; it is replaced at the next change."))),
        };
        let mut checker = Self {
            alignment: alignment.to_owned(),
            stations,
            texts: Vec::new(),
            new_text: String::new(),
            note,
            paste_armed: false,
            focus_new: false,
            area: None,
        };
        checker.reset_texts();
        checker
    }

    pub fn stations(&self) -> &[f64] {
        &self.stations
    }

    #[cfg(test)]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Keep the list under another alignment name (a save as new), written
    /// there at once.
    pub fn retarget(&mut self, project: &Project, alignment: &str) {
        if self.alignment != alignment {
            self.alignment = alignment.to_owned();
            self.write(project);
        }
    }

    fn reset_texts(&mut self) {
        self.texts = self.stations.iter().map(|&s| format_station(s, 2)).collect();
    }

    fn write(&mut self, project: &Project) {
        if let Err(error) = save(project, &self.alignment, &self.stations) {
            self.note = Some(error);
        }
    }

    /// Add one row per station in `text` (see [`parse_paste`]) and say how
    /// many were added and skipped.
    pub fn paste(&mut self, project: &Project, text: &str) {
        let pasted = parse_paste(text);
        let added = pasted.stations.len();
        self.stations.extend(pasted.stations);
        self.reset_texts();
        let rows = civil_engine::format::plural(added, "row");
        self.note = Some(match pasted.skipped {
            0 => format!("Pasted {rows}."),
            n => format!("Pasted {rows}; skipped {} with no station.", civil_engine::format::plural(n, "line")),
        });
        if added > 0 {
            self.write(project);
        }
    }

    /// The new-station row's Enter: one station adds a row; text with
    /// several lines or cells reads as a paste.
    pub fn add_typed(&mut self, project: &Project, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        match parse_station(text) {
            Some(station) => {
                self.stations.push(station);
                self.reset_texts();
                self.note = None;
                self.write(project);
                true
            }
            None if !parse_paste(text).stations.is_empty() => {
                self.paste(project, text);
                true
            }
            None => {
                self.note = Some(format!("'{}' is not a station: type 1+020.50 or 1020.5.", text.trim()));
                false
            }
        }
    }

    /// Put a typed station in row `index`; a text that isn't a station
    /// changes nothing and says why.
    pub fn set(&mut self, project: &Project, index: usize, text: &str) -> bool {
        if index >= self.stations.len() {
            return false;
        }
        match parse_station(text) {
            Some(station) => {
                self.stations[index] = station;
                self.note = None;
                self.reset_texts();
                self.write(project);
                true
            }
            None => {
                self.note = Some(format!("'{}' is not a station: row {} is unchanged.", text.trim(), index + 1));
                self.reset_texts();
                false
            }
        }
    }

    pub fn remove(&mut self, project: &Project, index: usize) {
        if index < self.stations.len() {
            self.stations.remove(index);
            self.reset_texts();
            self.write(project);
        }
    }

    pub fn clear(&mut self, project: &Project) {
        self.stations.clear();
        self.reset_texts();
        self.note = None;
        self.write(project);
    }

    /// Take a paste event meant for the checker: after the Paste button, or
    /// a several-line or tabbed paste into one of its fields, or any paste
    /// while no field has the keyboard and the pointer is over the checker.
    /// A one-cell paste into a focused field stays the field's.
    fn take_paste(&mut self, ui: &mut egui::Ui, field_focused: bool, hovered: bool) -> Option<String> {
        let nothing_focused = ui.memory(|m| m.focused().is_none());
        let armed = self.paste_armed;
        let mut taken = None;
        ui.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Paste(text) = event else { return true };
                let several = text.trim_end().contains(['\n', '\r', '\t']);
                let ours = armed || (field_focused && several) || (nothing_focused && hovered);
                if ours && taken.is_none() {
                    taken = Some(text.clone());
                    false
                } else {
                    true
                }
            });
        });
        if taken.is_some() {
            self.paste_armed = false;
        }
        taken
    }

    /// Draw the checker: its buttons, then one row per station and the
    /// new-station row. `ground` and `design` name what EG and FG are.
    pub fn ui(&mut self, ui: &mut egui::Ui, project: &Project, sources: &Sources, names: (Option<&str>, Option<&str>)) {
        // Rows from the last frame's fields decide where a paste goes, so
        // a paste is read before any field sees it this frame.
        let field_id = |i: usize| egui::Id::new(("station-check-row", i));
        let new_id = egui::Id::new("station-check-new");
        let field_focused = ui.memory(|m| {
            m.has_focus(new_id) || (0..self.stations.len()).any(|i| m.has_focus(field_id(i)))
        });
        let hovered = self.area.is_some_and(|rect| ui.rect_contains_pointer(rect));
        if let Some(text) = self.take_paste(ui, field_focused, hovered) {
            self.paste(project, &text);
            self.new_text.clear();
        }

        let (ground, design) = names;
        ui.horizontal_wrapped(|ui| {
            let paste = ui.button("Paste").on_hover_text("Add one row per line of the clipboard (a column copied from Excel); Ctrl+V does the same");
            if control::seen(paste, "Station checker: Paste", Kind::Button).clicked() {
                self.paste_armed = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            let copy = ui
                .add_enabled(!self.stations.is_empty(), egui::Button::new("Copy"))
                .on_hover_text("Copy the table as tab-separated text, to paste into Excel");
            if control::seen(copy, "Station checker: Copy", Kind::Button).clicked() {
                ui.ctx().copy_text(copy_text(&self.stations, sources));
                self.note = Some(format!("Copied {}.", civil_engine::format::plural(self.stations.len(), "row")));
            }
            let clear = ui.add_enabled(!self.stations.is_empty(), egui::Button::new("Clear all"));
            if control::seen(clear, "Station checker: Clear all", Kind::Button).clicked() {
                self.clear(project);
            }
            let source = |name: Option<&str>, none: &str| name.map_or_else(|| none.to_owned(), str::to_owned);
            ui.label(
                RichText::new(format!(
                    "EG: {} · FG: {} (unsaved edits included)",
                    source(ground, "no surface profile"),
                    source(design, "no design profile")
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(note) = &self.note {
            ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::WARNING));
        }

        let values: Vec<Values> = self.stations.iter().map(|&s| evaluate(sources, s)).collect();
        control::table("Station checker", &HEADINGS, || {
            self.stations
                .iter()
                .zip(&values)
                .map(|(&s, v)| {
                    vec![format_station(s, 2), elevation_text(v.eg), elevation_text(v.fg), slope_text(v.slope), v.note.clone()]
                })
                .collect()
        });

        let mut edit: Option<(usize, String)> = None;
        let mut delete = None;
        let mut add: Option<String> = None;
        let focus_new = std::mem::take(&mut self.focus_new);
        let scroll = egui::ScrollArea::both().id_salt("station-check-table").auto_shrink([false, false]).show(ui, |ui| {
            let mono = |t: &str| RichText::new(t).size(theme::font::SMALL).monospace();
            egui::Grid::new("station-check-grid").num_columns(7).spacing(vec2(10.0, 2.0)).striped(true).show(ui, |ui| {
                for heading in ["#", "Station", "EG elev", "FG elev", "FG slope %", "Note", ""] {
                    ui.label(mono(heading).color(theme::TEXT_DIM));
                }
                ui.end_row();
                for (i, v) in values.iter().enumerate() {
                    ui.label(mono(&format!("{:>3}", i + 1)));
                    let text = &mut self.texts[i];
                    let field = ui.add(
                        egui::TextEdit::singleline(text).id(field_id(i)).desired_width(96.0).font(egui::TextStyle::Monospace),
                    );
                    let field = control::seen_value(field, &format!("Station checker: Station {}", i + 1), Kind::Field, || text.clone());
                    if field.lost_focus() && *text != format_station(self.stations[i], 2) {
                        edit = Some((i, text.clone()));
                    }
                    ui.label(mono(&elevation_text(v.eg)));
                    ui.label(mono(&elevation_text(v.fg)));
                    ui.label(mono(&slope_text(v.slope)));
                    ui.label(RichText::new(&v.note).size(theme::font::SMALL).color(theme::TEXT_DIM));
                    let x = ui.small_button("×").on_hover_text("Delete this row");
                    if control::seen(x, &format!("Station checker: Delete row {}", i + 1), Kind::Button).clicked() {
                        delete = Some(i);
                    }
                    ui.end_row();
                }
                ui.label(mono("  +"));
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.new_text)
                        .id(new_id)
                        .hint_text("station")
                        .desired_width(96.0)
                        .font(egui::TextStyle::Monospace),
                );
                let new_text = &self.new_text;
                let field = control::seen_value(field, "Station checker: New station", Kind::Field, || new_text.clone());
                if focus_new {
                    field.request_focus();
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    add = Some(self.new_text.clone());
                }
                ui.label(RichText::new("Type a station and press Enter, or paste a column").size(theme::font::SMALL).color(theme::TEXT_DIM));
                ui.end_row();
            });
        });
        self.area = Some(scroll.inner_rect);

        if let Some((i, text)) = edit {
            self.set(project, i, &text);
        }
        if let Some(i) = delete {
            self.remove(project, i);
        }
        if let Some(text) = add {
            if self.add_typed(project, &text) {
                self.new_text.clear();
            }
            // Enter keeps typing in the new row, one station after another.
            self.focus_new = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::data::{AlignmentData, StaEquationData};
    use civil_engine::profile::VCurve;
    use civil_engine::Point;

    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-station-check-{tag}"));
        Project::new("P", root.path())
    }

    fn close(a: Option<f64>, b: f64) {
        let a = a.unwrap_or_else(|| panic!("no value, expected {b}"));
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn stations_read_as_typed() {
        assert_eq!(parse_station("1+020.50"), Some(1020.5));
        assert_eq!(parse_station("1020.5"), Some(1020.5));
        assert_eq!(parse_station("0+000"), Some(0.0));
        assert_eq!(parse_station(" 2+005 "), Some(2005.0));
        assert_eq!(parse_station("1020,5"), Some(1020.5));
        assert_eq!(parse_station("1+020,50"), Some(1020.5));
        assert_eq!(parse_station("-0+050"), Some(-50.0));
        assert_eq!(parse_station("12"), Some(12.0));
        for bad in ["", "Station", "1e3", "inf", "NaN", "1+", "+20", "1.5+020", "1..2", "PK 1+000"] {
            assert_eq!(parse_station(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_excel_paste_reads_one_station_per_line() {
        // A two-column copy with a heading row, a blank line, Windows line
        // ends and a label column before the station.
        let text = "Station\tNote\r\n0+000\tstart\r\n\r\n1+020.50\tbridge\r\nPT 3\t1040\r\nnotes\t\r\n1500\r\n";
        let pasted = parse_paste(text);
        assert_eq!(pasted.stations, vec![0.0, 1020.5, 1040.0, 1500.0]);
        assert_eq!(pasted.skipped, 2, "the heading and the 'notes' line");
    }

    #[test]
    fn a_paste_splits_at_semicolons_and_commas_and_keeps_a_decimal_comma() {
        assert_eq!(parse_paste("1+000;a\n1020,5;b").stations, vec![1000.0, 1020.5]);
        assert_eq!(parse_paste("1+000,a\n1020,5").stations, vec![1000.0, 1020.5]);
        assert_eq!(parse_paste("\"1+010\",x").stations, vec![1010.0]);
        assert_eq!(parse_paste("").skipped, 0);
    }

    /// A 300 m straight alignment starting at 1+000, with a design
    /// 100 → 102 (+2 %) to PVI 2 at 1+100, a 40 m crest curve there to
    /// 1+200 at 100 (−2 %), then a PVI with no curve and on to 1+300 at 103
    /// (+3 %); and a ground line 99 → 105 sampled every 100 m.
    fn sample() -> (Alignment, Design, ProfileLine) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 300.0), None)];
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let i = |s: f64| a.station_to_internal(s);
        let pvis = vec![
            Pvi::new(i(1000.0), 100.0),
            Pvi { station: i(1100.0), elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) },
            Pvi::new(i(1200.0), 100.0),
            Pvi::new(i(1300.0), 103.0),
        ];
        let profile = Profile::new(&pvis).unwrap();
        let ground = ProfileLine {
            name: "EG".into(),
            runs: vec![vec![(1000.0, 99.0), (1100.0, 101.0)], vec![(1200.0, 103.0), (1300.0, 105.0)]],
        };
        (a, Design { pvis, profile }, ground)
    }

    #[test]
    fn values_on_a_known_profile() {
        let (a, design, ground) = sample();
        let sources = Sources { ground: Some(&ground), design: Some(&design), geometry: Some(&a) };
        // On the first tangent: the displayed station is not the internal
        // one (start 1+000), so this checks the conversion too.
        let v = evaluate(&sources, 1050.0);
        close(v.eg, 100.0);
        close(v.fg, 101.0);
        close(v.slope, 0.02);
        assert_eq!(v.note, "");
        // Inside the crest curve, 10 m past its start (BVC 1+080): the
        // parabola z = z_bvc + g1·x + (g2−g1)/(2L)·x², grade g1 + (g2−g1)/L·x.
        let v = evaluate(&sources, 1090.0);
        close(v.fg, 101.6 + 0.02 * 10.0 - 0.04 / 80.0 * 100.0);
        close(v.slope, 0.02 - 0.04 / 40.0 * 10.0);
        assert_eq!(v.note, "In PVI 2's curve");
        // At the curve's PVI the grade is the curve's (0 at the middle of a
        // symmetric curve between ±2 %).
        let v = evaluate(&sources, 1100.0);
        close(v.slope, 0.0);
        close(v.fg, 101.8);
        assert_eq!(v.note, "PVI 2, in its curve");
        // A PVI with no curve: the grade ahead, the one behind in the note.
        let v = evaluate(&sources, 1200.0);
        close(v.fg, 100.0);
        close(v.slope, 0.03);
        assert_eq!(v.note, "PVI 3: grade ahead (behind -2.00%)");
        // The ends.
        let v = evaluate(&sources, 1300.0);
        close(v.slope, 0.03);
        assert_eq!(v.note, "PVI 4 (end): grade behind");
        // The ground's gap and the design's range.
        let v = evaluate(&sources, 1150.0);
        assert_eq!(v.eg, None);
        close(v.slope, -0.02);
        let v = evaluate(&sources, 999.0);
        assert_eq!((v.eg, v.fg, v.slope), (None, None, None));
        let v = evaluate(&sources, 1300.5);
        assert_eq!((v.eg, v.fg, v.slope), (None, None, None));
        // No design profile: only EG.
        let v = evaluate(&Sources { ground: Some(&ground), design: None, geometry: Some(&a) }, 1250.0);
        close(v.eg, 104.0);
        assert_eq!(v.fg, None);
    }

    #[test]
    fn a_station_equation_maps_displayed_stations_and_its_gap_has_no_values() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 200.0), None)];
        let data = AlignmentData {
            name: Some("A".into()),
            coord_geom: build::from_pis(&pis).unwrap(),
            // Back 0+100 = ahead 0+150: displayed 0+160 is 110 m along.
            sta_start: Some(0.0),
            sta_equations: vec![StaEquationData { sta_back: 100.0, sta_ahead: 150.0, sta_internal: Some(100.0), desc: None }],
            ..Default::default()
        };
        let a = Alignment::new(&data).unwrap();
        let pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 102.0)];
        let design = Design { profile: Profile::new(&pvis).unwrap(), pvis };
        let sources = Sources { ground: None, design: Some(&design), geometry: Some(&a) };
        close(evaluate(&sources, 160.0).fg, 101.1);
        let v = evaluate(&sources, 120.0);
        assert_eq!(v.fg, None);
        assert!(v.note.contains("gap"), "{}", v.note);
    }

    #[test]
    fn the_copy_is_tab_separated_with_headings_and_blank_cells_out_of_range() {
        let (a, design, ground) = sample();
        let sources = Sources { ground: Some(&ground), design: Some(&design), geometry: Some(&a) };
        let text = copy_text(&[1050.0, 1150.0, 2000.0], &sources);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Station\tEG elev\tFG elev\tFG slope (%)\tNote");
        assert_eq!(lines[1], "1+050.00\t100.000\t101.000\t2.00\t");
        assert_eq!(lines[2], "1+150.00\t\t101.000\t-2.00\t");
        assert_eq!(lines[3], "2+000.00\t\t\t\t");
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn the_station_list_is_kept_per_alignment() {
        let p = temp("persist");
        assert_eq!(load(&p, "Main Road").unwrap(), Vec::<f64>::new());
        let mut c = StationChecker::open(&p, "Main Road");
        c.paste(&p, "Station\n0+000\n1+020.50\n");
        assert_eq!(c.note(), Some("Pasted 2 rows; skipped 1 line with no station."));
        assert!(c.add_typed(&p, "1500"));
        assert!(!c.add_typed(&p, "abc"));
        assert!(c.set(&p, 0, "0+010"));
        assert!(!c.set(&p, 0, "x"));
        c.remove(&p, 1);
        assert_eq!(c.stations(), [10.0, 1500.0]);
        assert!(path(&p, "Main Road").ends_with("profile-checks/Main Road.json"));
        let again = StationChecker::open(&p, "Main Road");
        assert_eq!(again.stations(), [10.0, 1500.0]);
        assert!(StationChecker::open(&p, "Other").stations().is_empty());
        c.retarget(&p, "Other");
        assert_eq!(load(&p, "Other").unwrap(), vec![10.0, 1500.0]);
        c.clear(&p);
        assert!(load(&p, "Other").unwrap().is_empty());
        // A damaged file opens empty and says so.
        std::fs::write(path(&p, "Bad"), "{").unwrap();
        let bad = StationChecker::open(&p, "Bad");
        assert!(bad.stations().is_empty());
        assert!(bad.note().is_some_and(|n| n.contains("Cannot read")));
    }
}
