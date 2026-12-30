// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --drainage --project <folder>`: the drainage window (VB6
//! plan part 2, step 3). The design profile is drawn in the top part of the
//! window, never a tab: its elevation against station, with every high and
//! low point marked and each reach between them shaded and numbered. Below
//! a draggable divider, the window's lower part holds the same content the
//! superelevation window's Drainage tab had: the design profile's high and
//! low points, the reaches between them, `D`, `Q` and the corridor's cut
//! sides, ported from the VB6 form `DREN` (`Command10`, DREN:372-386; see
//! [`civil_engine::drainage`]).
//!
//! The form's two factors (its boxes 9 and 10; here **Rain intensity** and
//! **Carriageway half-width**, see [`DrainagePane::ui`]) are editable here, and an
//! explicit **Save** writes them to `drainage/<alignment>.json`; an explicit
//! **Export CSV** writes the reach table to
//! `reports/<alignment>_Drainage.csv`. Nothing is written otherwise. The corridor is one of the alignment's own: several
//! make a choice, and none (or a corridor that cannot build) leaves the cut
//! sides `-`. The design profile is one of the alignment's design (layout)
//! profiles ([`civil_engine::view::design_profiles`]), since the reaches come
//! from it rather than from a Land Desktop export; an existing-ground
//! (surface) profile is not offered. A drainage file that cannot be read is
//! reported, and Save refuses to overwrite it.
//!
//! `Q` is labelled a flow estimate with no units: the form's labels do not
//! say which number is the rain intensity and which the half width, nor in
//! what units (`DrainageSettings`; plan question 1).

use std::path::PathBuf;

use civil_engine::alignment::Alignment;
use civil_engine::corridor::CorridorData;
use civil_engine::drainage::{drainage_on, section_cuts, Drainage, DrainageSettings, PointKind, SectionCut};
use civil_engine::format::format_station;
use civil_engine::names::file_stem;
use civil_engine::profile::{Profile, ProfileData};
use civil_engine::project::Project;
use eframe::egui::{self, Align, Layout, RichText};

use crate::control::{self, Kind, Named as _};
use crate::drive::Driver;
use crate::screenshot;
use crate::theme;
use crate::save_dialog::{ReviewAction, ReviewLine, SaveDialog};
use crate::ui_kit;

/// The pane's state: the alignment's choices, the two editable factors and
/// the last table (for the run's state line and the graph).
#[derive(Default)]
pub struct DrainagePane {
    /// The alignment the state below belongs to; another one resets it.
    alignment: Option<String>,
    /// The alignment's built geometry, or why it cannot build: the reaches
    /// use it for the station equation (profile stations are internal,
    /// sections displayed). Read once, at [`reset`].
    line: Option<Result<Alignment, String>>,
    /// The alignment's profiles, and the chosen one (a design profile).
    profiles: Vec<ProfileData>,
    profile: usize,
    /// The alignment's corridors, and the chosen one (None: no cut sides).
    corridors: Vec<CorridorData>,
    corridor: Option<usize>,
    settings: DrainageSettings,
    /// The settings in `drainage/<alignment>.json` (None: no file yet), for
    /// the Saved/Unsaved line.
    saved: Option<DrainageSettings>,
    /// Why the file could not be read, when it exists but is not readable
    /// JSON: shown, and Save refuses to overwrite it.
    load_error: Option<String>,
    /// Cut sides per corridor, cached under the corridor's name.
    cuts: Option<(String, Result<Vec<SectionCut>, String>)>,
    /// The last table the tab drew; `state_line` reads it.
    table: Option<Table>,
    /// The last Save's result, shown beside the button.
    note: Option<String>,
    /// An existing report the export waits to overwrite, and the last
    /// export's result.
    export_confirm: Option<PathBuf>,
    export_note: Option<String>,
    /// The Save button was pressed: the window opens the Save review.
    save_asked: bool,
}

/// What the pane last made of its choices.
struct Table {
    /// The chosen profile's name, and the chosen corridor's.
    profile: Option<String>,
    corridor: Option<String>,
    /// The points and reaches, or why the profile could not be built.
    result: Result<Drainage, String>,
    /// The corridor is chosen but its sections could not be built: why.
    cuts_error: Option<String>,
    /// The chosen profile as built, when it builds: what the graph draws.
    drawn: Option<Profile>,
}

/// The saved factors of `alignment`: `Ok(None)` when it has no file, and an
/// error naming the file when it exists but cannot be read or parsed (so an
/// unreadable file is never mistaken for no file).
pub fn load(project: &Project, alignment: &str) -> Result<Option<DrainageSettings>, String> {
    let file = project.drainage_path(alignment);
    match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| format!("Cannot read {}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read {}: {e}", file.display())),
    }
}

/// Write the factors to `drainage/<alignment>.json`. A file that cannot be
/// read is never overwritten: its factors are unknown, and Save would guess.
pub fn save(project: &Project, alignment: &str, settings: &DrainageSettings) -> Result<PathBuf, String> {
    let file = project.drainage_path(alignment);
    if file.exists() {
        if let Err(e) = load(project, alignment) {
            return Err(format!("Not saved: {e}"));
        }
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = civil_engine::finite::json(settings, true, &file.display().to_string())?;
    // A failed write (disk full, a killed process) must leave the factors
    // that were there: the corridor's cuts would otherwise have none.
    civil_engine::project::write_atomic(&file, text)?;
    Ok(file)
}

/// The corridor's cut sides: build it from the project and take the state of
/// each side at each section.
fn build_cuts(project: &Project, corridor: &CorridorData) -> Result<Vec<SectionCut>, String> {
    let data = project.alignment(&corridor.alignment)?;
    let alignment = Alignment::new(&data).map_err(|e| e.to_string())?;
    let inputs = project.corridor_inputs(corridor, &project.surfaces())?;
    let sections = inputs.build(&alignment, corridor)?;
    Ok(section_cuts(&sections))
}

/// A cut side as the table writes it: `cut`, or `-` for a side not in cut
/// (fill or unknown) and for every side without a corridor.
fn cut_cell(cut: bool, known: bool) -> &'static str {
    if known && cut {
        "cut"
    } else {
        "-"
    }
}

/// The Drainage export, as `reports/<alignment>_Drainage.csv`: one row per
/// reach, the stations as the tab shows them, and a cut side as `cut` or
/// `-` (a side in fill, or with no corridor or one that cannot build).
fn reaches_csv(d: &Drainage, known: bool) -> String {
    let mut out = String::from("from,to,d,q,cut_left,cut_right\n");
    for r in &d.reaches {
        out.push_str(&format!(
            "{},{},{:.2},{:.2},{},{}\n",
            format_station(r.start.station, 3),
            format_station(r.end.station, 3),
            r.d,
            r.q,
            cut_cell(r.left_cut, known),
            cut_cell(r.right_cut, known)
        ));
    }
    out
}

impl DrainagePane {
    /// The alignment changed: read its profiles and corridors, its saved
    /// factors and the defaults for the choices. `corridor` is the first
    /// corridor in name order (its profile the first choice), or none.
    fn reset(&mut self, project: &Project, alignment: &str) {
        self.alignment = Some(alignment.to_owned());
        // Design (layout) profiles only: the reaches come from a design
        // line, never from an existing-ground profile.
        self.line = Some(project.alignment(alignment).and_then(|d| {
            Alignment::new(&d).map_err(|e| format!("'{alignment}' doesn't build: {e}"))
        }));
        let design = civil_engine::view::design_profiles(project, alignment).unwrap_or_default();
        let all = project.profiles(alignment);
        self.profiles = design
            .iter()
            .filter_map(|n| all.iter().find(|p| p.name.eq_ignore_ascii_case(n)).cloned())
            .collect();
        self.corridors = project.corridors().into_iter().filter(|c| c.alignment.eq_ignore_ascii_case(alignment)).collect();
        self.corridor = if self.corridors.is_empty() { None } else { Some(0) };
        // Start on the profile the corridor uses, when there is one.
        self.profile = self
            .corridor
            .and_then(|k| self.corridors.get(k))
            .and_then(|c| self.profiles.iter().position(|p| p.name.eq_ignore_ascii_case(&c.profile)))
            .unwrap_or(0);
        match load(project, alignment) {
            Ok(saved) => {
                self.saved = saved;
                self.settings = saved.unwrap_or_default();
                self.load_error = None;
            }
            Err(e) => {
                // Unknown factors: the defaults on screen are a guess, so
                // say why and let Save refuse rather than overwrite.
                self.saved = None;
                self.settings = DrainageSettings::default();
                self.load_error = Some(e);
            }
        }
        self.cuts = None;
        self.table = None;
        self.note = None;
        self.export_confirm = None;
        self.export_note = None;
    }

    /// When the window picks another alignment, start again for it.
    fn sync(&mut self, project: &Project, alignment: &str) {
        if self.alignment.as_deref() != Some(alignment) {
            self.reset(project, alignment);
        }
    }

    /// The chosen corridor's cut sides, built once per choice.
    fn sections(&mut self, project: &Project) -> Result<Vec<SectionCut>, String> {
        let Some(k) = self.corridor else { return Ok(Vec::new()) };
        let Some(corridor) = self.corridors.get(k) else { return Ok(Vec::new()) };
        if let Some((name, cuts)) = &self.cuts {
            if name.eq_ignore_ascii_case(&corridor.name) {
                return cuts.clone();
            }
        }
        let cuts = build_cuts(project, corridor);
        self.cuts = Some((corridor.name.clone(), cuts.clone()));
        cuts
    }

    /// Save would change the file: the factors differ from the saved ones
    /// (the defaults when there is no file yet). Refresh and a recalculation
    /// never touch the factors, so they never turn this on.
    fn dirty(&self) -> bool {
        self.settings != self.saved.unwrap_or_default()
    }

    /// Drop the edits: the factors as saved (the defaults with no file).
    fn discard(&mut self) {
        self.settings = self.saved.unwrap_or_default();
    }

    /// Save is offered only with something to write and a readable file.
    fn can_save(&self) -> bool {
        self.dirty() && self.load_error.is_none()
    }

    /// The Save button: write the factors, unless the file on disk exists
    /// but could not be read (see [`save`]).
    fn save_now(&mut self, project: &Project, alignment: &str) {
        match save(project, alignment, &self.settings) {
            Ok(file) => {
                self.saved = Some(self.settings);
                self.load_error = None;
                self.note = Some(format!("Saved to {}", file.display()));
            }
            Err(e) => self.note = Some(e),
        }
    }

    /// The Export CSV button: `reports/<alignment>_Drainage.csv` for the
    /// table on screen. An existing file is overwritten only after asking.
    fn export_row(&mut self, ui: &mut egui::Ui, project: &Project, alignment: &str, table: &Table) {
        let path = project.drainage_report_path(alignment);
        let known = table.corridor.is_some() && table.cuts_error.is_none();
        let reportable = matches!(&table.result, Ok(d) if !d.reaches.is_empty());
        ui.horizontal(|ui| {
            if let Some(asked) = self.export_confirm.clone() {
                ui.label(RichText::new(format!("{} exists. Overwrite?", asked.display())).color(theme::WARNING));
                if ui.button("Overwrite").named("Overwrite").clicked() {
                    self.export_confirm = None;
                    if let Ok(d) = &table.result {
                        self.export_report(&asked, d, known);
                    }
                }
                if ui.button("Cancel").named("Cancel").clicked() {
                    self.export_confirm = None;
                    self.export_note = Some("Export cancelled; nothing written.".to_owned());
                }
            } else {
                if ui.add_enabled(reportable, egui::Button::new("Export CSV")).named("Export CSV").on_hover_text(path.display().to_string()).clicked() {
                    if path.exists() {
                        self.export_confirm = Some(path.clone());
                    } else if let Ok(d) = &table.result {
                        self.export_report(&path, d, known);
                    }
                }
                if let Some(note) = &self.export_note {
                    ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
            }
        });
    }

    fn export_report(&mut self, path: &std::path::Path, d: &Drainage, known: bool) {
        let csv = reaches_csv(d, known);
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, csv))
            .map_err(|e| format!("Export failed: {e}"));
        self.export_note = Some(match result {
            Ok(()) => format!("Wrote {}", path.display()),
            Err(e) => e,
        });
    }

    /// Make the table from the choices and the current factors. The reaches
    /// go through the alignment ([`drainage_on`]): its profile is in internal
    /// stations while the sections are in displayed ones, so a station
    /// equation must not move a cut section out of its reach, and the table
    /// (and the CSV) show displayed stations.
    fn compute(&mut self, project: &Project) -> Table {
        let profile = self.profiles.get(self.profile).cloned();
        let corridor = self.corridor.and_then(|k| self.corridors.get(k)).map(|c| c.name.clone());
        let cuts = self.sections(project);
        let cuts_error = cuts.as_ref().err().cloned();
        let cuts = cuts.unwrap_or_default();
        let mut drawn = None;
        let result = match &profile {
            None => Err("This alignment has no design profile: the reaches come from a design (layout) profile, not an existing-ground one.".into()),
            Some(data) => match self.line.as_ref() {
                Some(Ok(line)) => match data.profile() {
                    Ok(built) => {
                        let d = drainage_on(line, &built, &cuts, self.settings);
                        drawn = Some(built);
                        Ok(d)
                    }
                    Err(e) => Err(e.to_string()),
                },
                Some(Err(e)) => Err(e.clone()),
                // `sync` always reads it before a compute; this is a guard.
                None => Err("The alignment has not been read yet.".into()),
            },
        };
        Table { profile: profile.map(|p| p.name), corridor, result, cuts_error, drawn }
    }

    /// The lower pane. `alignment` is the window's picked alignment.
    pub fn ui(&mut self, ui: &mut egui::Ui, project: &Project, alignment: &str) {
        self.sync(project, alignment);
        ui.label(ui_kit::heading("Drainage reaches"));
        ui.label(
            RichText::new(
                "High and low points of the design profile and the reaches between them (DREN Command10). \
                 Q = D × rain intensity × carriageway half-width: the reach length (m) times a depth of rain per hour (m/h) \
                 times the width draining to one side (m), so m³/h.",
            )
            .size(theme::font::SMALL)
            .color(theme::TEXT_DIM),
        );
        ui.add_space(theme::space::XS);

        // The choices: the design profile and the alignment's corridor.
        ui.horizontal(|ui| {
            ui.label("Design profile:");
            let names: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
            let current = names.get(self.profile).cloned().unwrap_or_else(|| "—".into());
            let mut pick = None;
            let shown = current.clone();
            let combo = egui::ComboBox::from_id_salt("drainage-profile").selected_text(current).width(220.0).show_ui(ui, |ui| {
                for (k, name) in names.iter().enumerate() {
                    if ui.selectable_label(self.profile == k, name).named(&format!("Design profile: {name}")).clicked() {
                        pick = Some(k);
                    }
                }
            });
            control::seen_value(combo.response, "Design profile", Kind::Button, || shown);
            if let Some(k) = pick {
                self.profile = k;
            }
            ui.separator();
            ui.label("Corridor:");
            let current = self.corridor.and_then(|k| self.corridors.get(k)).map_or_else(|| "(none)".into(), |c| c.name.clone());
            let mut pick: Option<Option<usize>> = None;
            let shown = current.clone();
            let combo = egui::ComboBox::from_id_salt("drainage-corridor").selected_text(current).width(220.0).show_ui(ui, |ui| {
                if ui.selectable_label(self.corridor.is_none(), "(none)").named("Corridor: (none)").clicked() {
                    pick = Some(None);
                }
                for (k, c) in self.corridors.iter().enumerate() {
                    if ui.selectable_label(self.corridor == Some(k), &c.name).named(&format!("Corridor: {}", c.name)).clicked() {
                        pick = Some(Some(k));
                    }
                }
            });
            control::seen_value(combo.response, "Corridor", Kind::Button, || shown);
            if let Some(p) = pick {
                self.corridor = p;
                self.cuts = None;
                self.note = None;
            }
            if ui.button("Refresh").named("Refresh").on_hover_text("Build the corridor again from the project").clicked() {
                self.cuts = None;
            }
        });

        // The form's two factors and the explicit Save.
        ui.horizontal(|ui| {
            // Road's form names its two boxes only by number. Its captions
            // are "intensidad m/hora" and "Semiancho calzada", and the
            // defaults (0.0016 and 4.25) and the units of Q = D × a × b
            // (m × m/h × m) say which is which. The file keeps the form's
            // field names (`text9`, `text10`).
            ui.label("Rain intensity (m/h)");
            let r = ui.add(egui::DragValue::new(&mut self.settings.text9).range(0.0..=1.0e6).speed(0.0001).max_decimals(6));
            control::seen_value(r, "Rain intensity", Kind::Field, || self.settings.text9.to_string())
                .on_hover_text("Depth of rain per hour, in metres (the form's \"intensidad m/hora\"; 0.0016 = 1.6 mm/h)");
            ui.label("Carriageway half-width (m)");
            let r = ui.add(egui::DragValue::new(&mut self.settings.text10).range(0.0..=1.0e6).speed(0.01).max_decimals(3));
            control::seen_value(r, "Carriageway half-width", Kind::Field, || self.settings.text10.to_string())
                .on_hover_text("The width that drains to one side, in metres (the form's \"Semiancho calzada\")");
            let save_hint = if self.load_error.is_some() {
                "The drainage file cannot be read; Save would not overwrite it"
            } else if self.dirty() {
                "Review, then write both factors to the project's drainage file (Ctrl+S)"
            } else {
                "No unsaved changes"
            };
            if ui.add_enabled(self.can_save(), ui_kit::save_button("Save", self.can_save())).named("Save").on_hover_text(save_hint).on_disabled_hover_text(save_hint).clicked() {
                self.save_asked = true;
            }
            let state = if self.saved == Some(self.settings) {
                "Saved in the project.".to_owned()
            } else if self.saved.is_some() {
                "Unsaved changes; Save writes them.".to_owned()
            } else if self.dirty() {
                format!("Not saved; Save writes drainage/{}.json.", file_stem(alignment))
            } else {
                "No drainage file yet; the factors are the defaults.".to_owned()
            };
            if let Some(error) = &self.load_error {
                // The file exists and is not readable: say why, and Save
                // will refuse rather than overwrite factors it cannot know.
                ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
            } else {
                match &self.note {
                    Some(note) if note.starts_with("Saved to") => {
                        ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM));
                    }
                    Some(note) => {
                        ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::DANGER));
                    }
                    None => {
                        ui.label(RichText::new(state).size(theme::font::SMALL).color(theme::TEXT_DIM));
                    }
                }
            }
        });
        ui.add_space(theme::space::SM);

        let table = self.compute(project);
        // The reach table's export sits above the table: it is written only
        // when its button is pressed, and asks before overwriting a file.
        self.export_row(ui, project, alignment, &table);
        ui.add_space(theme::space::SM);
        if let Some(error) = &table.cuts_error {
            ui.label(RichText::new(format!("Cut sides: corridor '{}': {error}", table.corridor.as_deref().unwrap_or("-"))).color(theme::DANGER));
        }
        match &table.result {
            Err(error) => error_line(ui, error),
            Ok(d) => {
                let known = table.corridor.is_some() && table.cuts_error.is_none();
                ui.label(ui_kit::heading("Points"));
                egui::Grid::new("drainage-points").num_columns(2).striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                    for h in ["Kind", "Station"] {
                        ui.label(ui_kit::col_head(h));
                    }
                    ui.end_row();
                    control::table("Points", &["Kind", "Station"], || {
                        d.points
                            .iter()
                            .map(|p| {
                                let kind = match p.kind {
                                    civil_engine::drainage::PointKind::High => "High",
                                    civil_engine::drainage::PointKind::Low => "Low",
                                };
                                vec![kind.to_owned(), format_station(p.station, 2)]
                            })
                            .collect()
                    });
                    for p in &d.points {
                        ui.label(match p.kind {
                            civil_engine::drainage::PointKind::High => "High",
                            civil_engine::drainage::PointKind::Low => "Low",
                        });
                        ui.label(format_station(p.station, 2));
                        ui.end_row();
                    }
                });
                if d.points.is_empty() {
                    ui.label("This profile has no high or low point (it is flat or one-way).");
                }
                ui.add_space(theme::space::SM);
                ui.label(ui_kit::heading("Reaches"));
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Grid::new("drainage-reaches").num_columns(6).striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                        for h in ["From", "To", "D (m)", "Q (flow estimate)", "Cut left", "Cut right"] {
                            ui.label(ui_kit::col_head(h));
                        }
                        ui.end_row();
                        control::table("Reaches", &["From", "To", "D (m)", "Q (flow estimate)", "Cut left", "Cut right"], || {
                            d.reaches
                                .iter()
                                .map(|r| {
                                    vec![
                                        format_station(r.start.station, 2),
                                        format_station(r.end.station, 2),
                                        format!("{:.2}", r.d),
                                        format!("{:.2}", r.q),
                                        cut_cell(r.left_cut, known).to_string(),
                                        cut_cell(r.right_cut, known).to_string(),
                                    ]
                                })
                                .collect()
                        });
                        for r in &d.reaches {
                            ui.label(format_station(r.start.station, 2));
                            ui.label(format_station(r.end.station, 2));
                            ui.label(format!("{:.2}", r.d));
                            ui.label(format!("{:.2}", r.q));
                            ui.label(cut_cell(r.left_cut, known));
                            ui.label(cut_cell(r.right_cut, known));
                            ui.end_row();
                        }
                    });
                });
                if known {
                    ui.label(
                        RichText::new("A side is cut when any section in the reach is cut on it; '-' is a side in fill or unknown.")
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                    );
                }
            }
        }
        self.table = Some(table);
    }

    /// One line of the window's state, for a driven run's end (and the
    /// check script): the points, reaches, D, Q and cut sides, the two
    /// factors and whether they are saved.
    pub fn state_line(&self) -> String {
        let Some(table) = &self.table else { return "drainage -".to_owned() };
        let d = match &table.result {
            Ok(d) => d,
            Err(e) => return format!("drainage error: {e}"),
        };
        let known = table.corridor.is_some() && table.cuts_error.is_none();
        let ds: Vec<String> = d.reaches.iter().map(|r| format!("{:.2}", r.d)).collect();
        let qs: Vec<String> = d.reaches.iter().map(|r| format!("{:.2}", r.q)).collect();
        let cuts: Vec<String> = d.reaches.iter().map(|r| format!("{}/{}", cut_cell(r.left_cut, known), cut_cell(r.right_cut, known))).collect();
        let saved = if let Some(e) = &self.load_error {
            format!("unreadable: {e}")
        } else if self.saved == Some(self.settings) {
            "saved".to_owned()
        } else if self.saved.is_some() {
            "unsaved".to_owned()
        } else {
            "not saved".to_owned()
        };
        let export = if self.export_confirm.is_some() {
            "asked"
        } else if self.export_note.as_deref().is_some_and(|n| n.starts_with("Wrote")) {
            "wrote"
        } else {
            "-"
        };
        format!(
            "drainage {} | profile {} | corridor {} | {} pts | {} reaches | d [{}] | q [{}] | cut [{}] | text9 {} | text10 {} | save {} | export {export} | {saved}",
            self.alignment.as_deref().unwrap_or("-"),
            table.profile.as_deref().unwrap_or("-"),
            table.corridor.as_deref().unwrap_or("-"),
            d.points.len(),
            d.reaches.len(),
            ds.join(", "),
            qs.join(", "),
            cuts.join(", "),
            self.settings.text9,
            self.settings.text10,
            if self.can_save() { "on" } else { "off" }
        )
    }

    /// What the graph draws: the alignment, the built profile and the
    /// drainage of the table on screen, when all three build.
    fn graph(&self) -> Option<(&Alignment, &Profile, &Drainage)> {
        let table = self.table.as_ref()?;
        let Ok(line) = self.line.as_ref()? else { return None };
        let profile = table.drawn.as_ref()?;
        let d = table.result.as_ref().ok()?;
        Some((line, profile, d))
    }
}

/// `civil-editor --drainage`: the drainage window. The design profile with
/// its high and low points and reaches is always in the top part of the
/// window; the lower part (the choices, the two factors, Save, Export CSV
/// and the two tables) is resized by the divider between them, like the
/// superelevation window's tabs.
pub struct DrainageApp {
    project: Project,
    names: Vec<String>,
    picked: Option<usize>,
    /// A typed `--open` name that is not in the project: why nothing opened.
    load_error: Option<String>,
    pane: DrainagePane,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    /// The ask that is open: what the answer goes on to.
    leave: Option<LeaveTo>,
    /// The Save review that is open (hunt 5, answer 3d).
    review: Option<SaveDialog>,
    /// The close ask's Save opened the review: where its write goes on to.
    after_save: Option<LeaveTo>,
    /// What the Open menu last did: the window it started, or why not.
    open_note: Option<Result<String, String>>,
}

/// What the window was asked to do while it had edits that are not saved:
/// it waits for the Save, Discard edits or Cancel ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaveTo {
    /// Close the window (its Close button, or the title bar's X).
    Close,
    /// Show the alignment at this place in the list.
    Pick(usize),
}

impl DrainageApp {
    /// Open on `project`'s alignments. `pick` selects one at once.
    pub fn new(cc: &eframe::CreationContext<'_>, folder: PathBuf, pick: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        theme::apply(&cc.egui_ctx);
        let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_owned();
        let project = Project::new(&name, &folder);
        let mut app = Self::with_project(project, shot);
        if let Some(name) = pick {
            app.pick_named(name);
        }
        app
    }

    /// Test seam (the window hunt): the window on `project`, `pick` opened.
    #[cfg(test)]
    pub(crate) fn hunt_open(project: Project, pick: Option<&str>) -> Self {
        let mut app = Self::with_project(project, None);
        if let Some(name) = pick {
            app.pick_named(name);
        }
        app
    }

    fn with_project(project: Project, screenshot: Option<screenshot::Task>) -> Self {
        let names = project.alignments().into_iter().filter_map(|a| a.name).collect();
        Self {
            project,
            names,
            picked: None,
            load_error: None,
            pane: DrainagePane::default(),
            screenshot,
            drive: None,
            close_now: false,
            leave: None,
            review: None,
            after_save: None,
            open_note: None,
        }
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    fn pick_named(&mut self, name: &str) {
        if let Some(k) = self.names.iter().position(|n| n == name || n.replace(' ', "_") == name) {
            self.picked = Some(k);
        } else {
            self.load_error = Some(format!("No alignment named '{name}' in this project"));
        }
    }

    /// One line of what the window shows now; a driven run prints it at the
    /// end, and the check script reads it.
    fn state_line(&self) -> String {
        let name = self.picked.map_or("-".to_owned(), |k| self.names[k].clone());
        format!("drainage-window: {name} | {}", self.pane.state_line())
    }

    /// Close, or show another alignment: at once with nothing unsaved,
    /// otherwise the ask opens first. Hunt 5: both dropped the edited
    /// factors without a word.
    fn request(&mut self, to: LeaveTo) {
        if to == LeaveTo::Pick(self.picked.unwrap_or(usize::MAX)) {
            return;
        }
        if self.picked.is_some() && self.pane.dirty() {
            self.leave = Some(to);
        } else {
            self.go(to);
        }
    }

    fn go(&mut self, to: LeaveTo) {
        match to {
            LeaveTo::Close => self.close_now = true,
            LeaveTo::Pick(k) => {
                self.picked = Some(k);
                self.load_error = None;
            }
        }
    }

    /// The ask's answer. Save opens the Save review, as the Save button
    /// does; its write goes on (a refusal stays in the review, and the
    /// review's Cancel stays, edits kept). Discard edits goes on without
    /// writing; Cancel stays.
    fn answer_leave(&mut self, answer: ui_kit::Leave) {
        let Some(to) = self.leave.take() else { return };
        match answer {
            ui_kit::Leave::Save => {
                self.start_save();
                if self.review.is_some() {
                    self.after_save = Some(to);
                }
            }
            ui_kit::Leave::Discard => {
                // The factors go back to the saved ones, so the window
                // that stays open (another alignment) starts clean.
                self.pane.discard();
                self.go(to);
            }
            ui_kit::Leave::Cancel => {}
        }
    }

    /// Ctrl+S: what the Save button does, when it is enabled.
    fn save_shortcut(&mut self) {
        self.start_save();
    }

    /// The Save button, Ctrl+S and the close ask's Save: open the review of
    /// the factors the write changes. Nothing is written until its Save.
    fn start_save(&mut self) {
        let Some(k) = self.picked else { return };
        if !self.pane.can_save() {
            return;
        }
        let name = self.names[k].clone();
        let old = self.pane.saved.unwrap_or_default();
        let new = self.pane.settings;
        let mut lines = Vec::new();
        if new.text9 != old.text9 {
            lines.push(ReviewLine::plain(format!("Rain intensity: from {} to {} m/h", old.text9, new.text9)));
        }
        if new.text10 != old.text10 {
            lines.push(ReviewLine::plain(format!("Carriageway half-width: from {} to {} m", old.text10, new.text10)));
        }
        let mut dialog = SaveDialog::new(
            format!("Save the drainage factors of '{name}'"),
            format!("Writes drainage/{}.json in the project; the drainage table and its report use the new factors.", file_stem(&name)),
        );
        dialog.section("Changes", lines);
        self.review = Some(dialog);
    }

    /// The review's Save: write the factors. A refusal stays in the review;
    /// a write goes on where the close ask was going.
    fn finish_review(&mut self) {
        let Some(k) = self.picked else { return };
        let name = self.names[k].clone();
        self.pane.save_now(&self.project, &name);
        if self.pane.dirty() {
            let why = self.pane.note.clone().unwrap_or_else(|| "Not saved".to_owned());
            if let Some(dialog) = &mut self.review {
                dialog.error = Some(why);
            }
            return;
        }
        self.review = None;
        if let Some(to) = self.after_save.take() {
            self.go(to);
        }
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::DRAINAGE);
            ui.separator();
            let current = self.picked.map(|k| self.names[k].clone()).unwrap_or_else(|| "Pick an alignment".to_owned());
            let mut choice = None;
            let shown = current.clone();
            let combo = egui::ComboBox::from_id_salt("drainage-alignment").selected_text(current).width(220.0).show_ui(ui, |ui| {
                for (k, name) in self.names.iter().enumerate() {
                    if ui.selectable_label(self.picked == Some(k), name).named(&format!("Alignment: {name}")).clicked() {
                        choice = Some(k);
                    }
                }
            });
            control::seen_value(combo.response, "Alignment", Kind::Button, || shown);
            if let Some(k) = choice {
                self.request(LeaveTo::Pick(k));
            }
            ui.separator();
            // The alignment's other windows: the same menu in every window.
            if let Some(k) = self.picked {
                let name = self.names[k].clone();
                let corridors = crate::open_window::corridors_on(&self.project, &name);
                if let Some(window) = ui_kit::open_menu(ui, &[crate::open_window::Sibling::Drainage], !corridors.is_empty()) {
                    self.open_note = Some(crate::open_window::open_sibling(window, &self.project.dir, &name, corridors.first().map(String::as_str), None));
                }
                match &self.open_note {
                    Some(Ok(done)) => {
                        ui.label(RichText::new(done).size(theme::font::SMALL).color(theme::TEXT_DIM));
                    }
                    Some(Err(why)) => {
                        ui.label(RichText::new(why).size(theme::font::SMALL).color(theme::WARNING));
                    }
                    None => {}
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").named("Close").clicked() {
                    self.request(LeaveTo::Close);
                }
                ui.label(RichText::new("Saves only on request").size(theme::font::SMALL).color(theme::TEXT_DIM))
                    .on_hover_text("Only Save and Export CSV write a file");
                if self.picked.is_some() {
                    ui.separator();
                    ui.label(RichText::new(format!("Project: {}", self.project.name)).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
            });
        });
    }

    /// The top part: the chosen design profile with its high and low points
    /// and the reaches between them, or why there is nothing to draw. The
    /// lower pane is drawn first, so the graph reads this frame's table.
    fn profile_pane(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = &self.load_error {
            error_line(ui, error);
            return;
        }
        if self.picked.is_none() {
            if self.names.is_empty() { ui_kit::empty_state(ui, "This project has no alignments.", "Create or import an alignment, then open this window again.") } else { ui_kit::empty_state(ui, "Pick an alignment above.", "") }
            return;
        }
        match self.pane.graph() {
            Some((alignment, profile, d)) => {
                ui.horizontal(|ui| {
                    ui.label(ui_kit::heading("Design profile"));
                    if let Some(name) = self.pane.table.as_ref().and_then(|t| t.profile.as_deref()) {
                        ui.label(RichText::new(name).color(theme::PROFILE_DESIGN));
                    }
                    ui.label(RichText::new("High and low points and the reaches between them").size(theme::font::SMALL).color(theme::TEXT_DIM));
                });
                draw_profile(ui, alignment, profile, d);
            }
            None => {
                // The pane's table carries the reason when it has none to
                // draw; with no table yet there is nothing to say.
                if let Some(Err(error)) = self.pane.table.as_ref().map(|t| &t.result) {
                    error_line(ui, error);
                }
            }
        }
    }

    /// The lower part: the choices, the two factors, Save, Export CSV and
    /// the two tables, scrolling when the divider leaves them little room.
    fn lower_pane(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("drainage-lower-scroll").auto_shrink([false, false]).show(ui, |ui| {
            if let Some(error) = &self.load_error {
                error_line(ui, error);
            } else if let Some(k) = self.picked {
                let name = self.names[k].clone();
                self.pane.ui(ui, &self.project, &name);
                if std::mem::take(&mut self.pane.save_asked) {
                    self.start_save();
                }
            } else {
                if self.names.is_empty() { ui_kit::empty_state(ui, "This project has no alignments.", "Create or import an alignment, then open this window again.") } else { ui_kit::empty_state(ui, "Pick an alignment above.", "") }
            }
        });
    }
}

/// The design profile's elevation against station in the top of the window:
/// the profile line, each high and low point marked where it truly is, and
/// every reach between two points shaded and numbered. `D` and `Q` are in
/// the table below.
fn draw_profile(ui: &mut egui::Ui, alignment: &Alignment, profile: &Profile, d: &Drainage) {
    let height = (ui.available_height() - 46.0).max(160.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::PANEL);
    let plot = rect.shrink2(egui::vec2(74.0, 40.0));
    let (x0, x1) = (profile.start(), profile.end());
    let span = (x1 - x0).max(1e-9);
    let runs = profile.polylines(span / 600.0);
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for run in &runs {
        for (_, z) in run {
            low = low.min(*z);
            high = high.max(*z);
        }
    }
    if !low.is_finite() || !high.is_finite() {
        return;
    }
    // A flat profile still gets a band to draw in.
    if high - low < 1e-9 {
        (low, high) = (low - 1.0, high + 1.0);
    }
    let pad = (high - low) * 0.12;
    let (low, high) = (low - pad, high + pad);
    let px = |x: f64| plot.left() + (((x - x0) / span) * f64::from(plot.width())) as f32;
    let py = |z: f64| plot.bottom() - (((z - low) / (high - low)) * f64::from(plot.height())) as f32;
    let font = egui::FontId::proportional(theme::font::TINY);
    painter.rect_stroke(plot, 0.0, egui::Stroke::new(1.0, theme::DIVIDER), egui::StrokeKind::Inside);
    // Grid and labels: stations as the user reads them, elevations in metres.
    for k in 0..=5 {
        let x = x0 + span * f64::from(k) / 5.0;
        let sx = px(x);
        painter.line_segment([egui::pos2(sx, plot.top()), egui::pos2(sx, plot.bottom())], egui::Stroke::new(1.0, theme::DIVIDER));
        painter.text(
            egui::pos2(sx, plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format_station(alignment.internal_to_station(x), 2),
            font.clone(),
            theme::TEXT_DIM,
        );
    }
    for k in 0..=4 {
        let z = low + (high - low) * f64::from(k) / 4.0;
        let sy = py(z);
        painter.line_segment([egui::pos2(plot.left(), sy), egui::pos2(plot.right(), sy)], egui::Stroke::new(1.0, theme::DIVIDER));
        painter.text(egui::pos2(plot.left() - 6.0, sy), egui::Align2::RIGHT_CENTER, format!("{z:.2}"), font.clone(), theme::TEXT_DIM);
    }
    painter.text(egui::pos2(rect.left() + 6.0, rect.top() + 4.0), egui::Align2::LEFT_TOP, "elevation (m)", font.clone(), theme::TEXT_DIM);
    // The reaches: a band from point to point, numbered along the top. The
    // two rows keep the numbers apart where neighbouring reaches are short.
    for (k, r) in d.reaches.iter().enumerate() {
        let a = px(alignment.station_to_internal(r.start.station));
        let b = px(alignment.station_to_internal(r.end.station));
        let band = egui::Rect::from_min_max(egui::pos2(a, plot.top()), egui::pos2(b, plot.bottom()));
        let tint = theme::PROFILE_CURVE.gamma_multiply(if k % 2 == 0 { 0.10 } else { 0.18 });
        painter.rect_filled(band, 0.0, tint);
        let y = plot.top() + 4.0 + (k % 2) as f32 * 15.0;
        painter.text(
            egui::pos2((a + b) / 2.0, y),
            egui::Align2::CENTER_TOP,
            format!("Reach {}", k + 1),
            font.clone(),
            theme::PROFILE_CURVE,
        );
    }
    // The design profile itself, one polyline per run between gaps.
    for run in &runs {
        let points: Vec<egui::Pos2> = run.iter().map(|(x, z)| egui::pos2(px(*x), py(*z))).collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, theme::PROFILE_DESIGN)));
    }
    // The points: a crest a triangle up, a sag a triangle down, at the
    // point's true station on the profile, with its displayed station.
    for p in &d.points {
        let x = alignment.station_to_internal(p.station);
        let Some(z) = profile.elevation_at(x) else { continue };
        let c = egui::pos2(px(x), py(z));
        let (label, color, up, down) = match p.kind {
            PointKind::High => ("High", theme::WARNING, -8.0, 5.0),
            PointKind::Low => ("Low", theme::PRIMARY, 5.0, -8.0),
        };
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(c.x, c.y + up), egui::pos2(c.x + 6.0, c.y + down), egui::pos2(c.x - 6.0, c.y + down)],
            color,
            egui::Stroke::new(1.0, theme::CANVAS),
        ));
        let (anchor, ty) = if p.kind == PointKind::High { (egui::Align2::CENTER_BOTTOM, c.y - 11.0) } else { (egui::Align2::CENTER_TOP, c.y + 11.0) };
        painter.text(egui::pos2(c.x, ty), anchor, format!("{label} {}", format_station(p.station, 2)), font.clone(), color);
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Design profile").color(theme::PROFILE_DESIGN));
        ui.label(RichText::new("High").color(theme::WARNING));
        ui.label(RichText::new("Low").color(theme::PRIMARY));
        ui.label(RichText::new("Reaches shaded and numbered").color(theme::PROFILE_CURVE));
    });
}

/// A red error line, as the window's other panes write one.
fn error_line(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::DANGER));
}

impl eframe::App for DrainageApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(driver) = &mut self.drive {
            driver.tick(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(task) = &mut self.screenshot {
            if task.tick(&ctx) {
                self.screenshot = None;
                self.close_now = true;
            }
        }
        if self.drive.as_ref().is_some_and(Driver::finished) {
            self.drive = None;
            self.close_now = true;
            // What a driven run ended on, for the check script to read.
            println!("{}", self.state_line());
        }
        // The window's own close (its title bar X) asks about unsaved
        // factors; it closes at once when there are none.
        if ctx.input(|input| input.viewport().close_requested()) && !self.close_now {
            self.request(LeaveTo::Close);
            if !self.close_now {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        // Ctrl+S is Save, as its button.
        if self.leave.is_none() && self.review.is_none() && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save_shortcut();
        }
        egui::Panel::top("drainage-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::bottom("drainage-lower")
            .resizable(true)
            .default_size(430.0)
            .size_range(220.0..=680.0)
            .frame(theme::dock_frame())
            .show(ui, |ui| self.lower_pane(ui));
        // The lower pane's edits reach the graph in the frame it is drawn.
        egui::CentralPanel::default()
            .frame(theme::content_frame())
            .show(ui, |ui| self.profile_pane(ui));
        if let Some(to) = self.leave {
            let (title, hint) = match to {
                LeaveTo::Close => ("Close Road Drainage?".to_owned(), "Save opens the Save review; its Save writes the factors, then the window closes. Discard edits closes without writing."),
                LeaveTo::Pick(k) => (format!("Show '{}'?", self.names[k]), "Save opens the Save review; its Save writes the factors, then shows the other alignment. Discard edits shows it without writing."),
            };
            let name = self.picked.map(|k| self.names[k].clone()).unwrap_or_default();
            if let Some(answer) = ui_kit::leave_ask(&ctx, &title, &format!("The drainage factors of '{name}' have edits that are not saved."), hint) {
                self.answer_leave(answer);
            }
        }
        if let Some(dialog) = &mut self.review {
            match dialog.show(&ctx) {
                ReviewAction::Save => self.finish_review(),
                ReviewAction::Cancel => {
                    self.review = None;
                    self.after_save = None;
                }
                ReviewAction::None => {}
            }
        }
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::StaEquationData;
    use civil_engine::alignment::AlignmentData;
    use civil_engine::corridor::Side;
    use civil_engine::profile::{Pvi, Source};
    use civil_engine::subassembly::{
        AssemblyFile, LinkTemplate, Mark, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, ASSEMBLY_VERSION, VERSION,
    };
    use civil_engine::surface::{Definition, SurfaceData, Tin};
    use civil_engine::test_support::TempDir;
    use civil_engine::Point;

    /// Write a project file as the plugin's commands do.
    fn write_json(path: std::path::PathBuf, text: String) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A project with alignment `Main` (a straight 400 m north) and its
    /// design profile `FG`: high at 100, low at 200, high at 300, so two
    /// 100 m reaches.
    fn project(tag: &str) -> (TempDir, Project) {
        project_with(tag, Vec::new())
    }

    /// [`project`] with a station equation at internal 250 shown as 1250:
    /// the profile stays in internal stations, the sections are displayed.
    fn project_with_equation(tag: &str) -> (TempDir, Project) {
        project_with(tag, vec![StaEquationData { sta_back: 250.0, sta_ahead: 1250.0, sta_internal: None, desc: None }])
    }

    fn project_with(tag: &str, sta_equations: Vec<StaEquationData>) -> (TempDir, Project) {
        let dir = TempDir::new(tag);
        let p = Project::new("P", dir.path());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), sta_equations, ..Default::default() }).unwrap();
        p.save_profile(&civil_engine::profile::ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 106.0), Pvi::new(200.0, 100.0), Pvi::new(300.0, 106.0), Pvi::new(400.0, 100.0)],
            ..Default::default()
        })
        .unwrap();
        (dir, p)
    }

    fn tab() -> DrainagePane {
        DrainagePane::default()
    }

    impl DrainagePane {
        /// [`sync`] then [`compute`], as the tab does on its first frame.
        fn compute_for(&mut self, p: &Project, alignment: &str) {
            self.sync(p, alignment);
            let table = self.compute(p);
            self.table = Some(table);
        }

        fn table(&self) -> &Table {
            self.table.as_ref().expect("the tab computed a table")
        }
    }

    #[test]
    fn the_profile_gives_three_points_two_reaches_and_q() {
        let (_dir, p) = project("draintab-points");
        let mut t = tab();
        t.compute_for(&p, "Main");
        let table = t.table();
        let d = table.result.as_ref().expect("the profile builds");
        assert_eq!(d.points.len(), 3, "{:?}", d.points);
        assert_eq!(d.reaches.len(), 2);
        for r in &d.reaches {
            assert!((r.d - 100.0).abs() < 1e-9, "{r:?}");
            // 100 × 0.0016 × 4.25
            assert!((r.q - 0.68).abs() < 1e-9, "{r:?}");
            assert!(!r.left_cut && !r.right_cut, "no corridor: no cut side");
        }
        assert_eq!(table.corridor, None);
        let line = t.state_line();
        assert!(line.contains("3 pts") && line.contains("2 reaches") && line.contains("cut [-/-, -/-]"), "{line}");
        assert!(line.contains("text9 0.0016") && line.contains("text10 4.25") && line.ends_with("not saved"), "{line}");
    }

    #[test]
    fn the_factors_scale_q_and_the_file_round_trips() {
        let (_dir, p) = project("draintab-settings");
        let mut t = tab();
        t.sync(&p, "Main");
        t.settings = DrainageSettings { text9: 0.002, text10: 5.0 };
        t.compute_for(&p, "Main");
        let d = t.table().result.as_ref().expect("builds");
        assert!((d.reaches[0].q - 1.0).abs() < 1e-9, "100 × 0.002 × 5: {:?}", d.reaches[0]);
        // Nothing is written until save() is asked.
        assert!(!p.drainage_path("Main").exists());
        assert_eq!(load(&p, "Main").unwrap(), None, "no file is not an error");
        let file = save(&p, "Main", &t.settings).unwrap();
        assert_eq!(file, p.drainage_path("Main"));
        assert_eq!(load(&p, "Main").unwrap(), Some(DrainageSettings { text9: 0.002, text10: 5.0 }));
        // A fresh tab reads them back.
        let mut t = tab();
        t.sync(&p, "Main");
        assert_eq!(t.settings, DrainageSettings { text9: 0.002, text10: 5.0 });
        assert_eq!(t.saved, Some(t.settings));
    }

    /// The composer copy the cut-side test builds: a 3.5 m lane at -2 %, a
    /// 1.5 m shoulder at -4 % and a 50 % daylight to the ground, mirrored.
    fn save_road_copy(p: &Project) {
        let point = |name: &str, code: &str, from: Option<&str>, rule: RuleTemplate| PointTemplate { rme: Vec::new(),
            name: name.into(),
            codes: vec![code.into()],
            line_by_name: false,
            from: from.map(str::to_owned),
            rule,
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        let link = |from: &str, to: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false };
        let sub = Subassembly {
            version: VERSION,
            name: "Road Lane".into(),
            side: Side::Left,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points: vec![
                point("E", "ETW", None, RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) }),
                point("S", "EPS", Some("E"), RuleTemplate::WidthSlope { width: ParamValue::Number(1.5), slope: ParamValue::Number(-4.0) }),
                point("DL", "DL", Some("S"), RuleTemplate::SlopeToSurface { cut: ParamValue::Number(50.0), fill: ParamValue::Number(50.0) }),
            ],
            links: vec![link("Origin", "E"), link("E", "S"), link("S", "DL")],
            shapes: Vec::new(),
            logic: None,
        };
        let file = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: "Road".into(),
            pieces: vec![Piece { subassembly: "Road Lane".into(), side: None, attach: None, values: Vec::new(), mirror: true }],
        };
        let composer = p.dir.join("composer");
        sub.save(&composer.join("subassemblies/Road Lane.json")).unwrap();
        file.save(&composer.join("assemblies/Road.json")).unwrap();
    }

    /// A 5 % ground plane falling east through 101 m at e 0: west (left) is
    /// above a road at 101, east (right) below it.
    fn save_ground(p: &Project) {
        let tin = Tin {
            vertices: vec![[-50.0, -50.0, 103.5], [100.0, -50.0, 96.0], [-50.0, 450.0, 103.5], [100.0, 450.0, 96.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2]],
        };
        let surface = SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: Definition::Tin,
            style: Default::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin,
        };
        write_json(p.surface_path("EG"), serde_json::to_string_pretty(&surface).unwrap());
    }

    fn save_corridor(p: &Project, name: &str) {
        let corridor = CorridorData {
            name: name.into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: Some("EG".into()),
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        };
        write_json(p.corridor_path(name), serde_json::to_string_pretty(&corridor).unwrap());
    }

    /// The tab's corridor choice builds the sections and their cut sides:
    /// no corridor is `-`, a corridor marks the reaches cut where a section
    /// is in cut there.
    #[test]
    fn a_corridor_gives_the_cut_sides_and_none_gives_dashes() {
        let (_dir, p) = project("draintab-cuts");
        save_road_copy(&p);
        save_ground(&p);
        save_corridor(&p, "Main Road");
        save_corridor(&p, "Main Road 2");
        let mut t = tab();
        t.sync(&p, "Main");
        assert_eq!(t.corridors.len(), 2, "the alignment's two corridors");
        assert_eq!(t.corridor, Some(0));
        // The corridor's profile is the default design profile.
        assert_eq!(t.profiles[t.profile].name, "FG");
        t.compute_for(&p, "Main");
        assert!(t.table().cuts_error.is_none(), "{:?}", t.table().cuts_error);
        let d = t.table().result.as_ref().expect("the profile builds");
        assert_eq!(d.reaches.len(), 2);
        // The profile is at 100 m at the reach's end and the ground is above
        // it there on both sides: both reaches have a cut section.
        assert!(d.reaches.iter().all(|r| r.left_cut && r.right_cut), "{:?}", d.reaches);
        let line = t.state_line();
        assert!(line.contains("corridor Main Road") && line.contains("cut [cut/cut, cut/cut]"), "{line}");
        // The choice "(none)" hides them.
        t.corridor = None;
        t.cuts = None;
        t.compute_for(&p, "Main");
        let d = t.table().result.as_ref().expect("builds");
        assert!(d.reaches.iter().all(|r| !r.left_cut && !r.right_cut));
        assert!(t.state_line().contains("cut [-/-, -/-]"), "{}", t.state_line());
    }

    #[test]
    fn a_corridor_that_cannot_build_leaves_the_cut_sides_dashes_and_says_why() {
        let (_dir, p) = project("draintab-bad");
        // No assembly saved: the corridor cannot build.
        save_corridor(&p, "Main Road");
        let mut t = tab();
        t.compute_for(&p, "Main");
        assert!(t.table().cuts_error.is_some(), "the corridor build is refused");
        let d = t.table().result.as_ref().expect("the profile still gives its reaches");
        assert!(d.reaches.iter().all(|r| !r.left_cut && !r.right_cut));
        assert!(t.state_line().contains("cut [-/-, -/-]"));
    }

    /// The combo offers design (layout) profiles only: an existing-ground
    /// (surface) profile is not a reach source and is left out, and an
    /// alignment with none says so rather than falling back to the ground.
    #[test]
    fn only_design_profiles_are_offered() {
        let (_dir, p) = project("draintab-design");
        p.save_profile(&ProfileData {
            name: "EG".into(),
            alignment: "Main".into(),
            source: Source::Surface { surface: "Ground".into(), offset: 0.0 },
            ..Default::default()
        })
        .unwrap();
        let mut t = tab();
        t.compute_for(&p, "Main");
        let names: Vec<&str> = t.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["FG"], "the design profile only, not the surface profile");
        assert_eq!(t.table().profile.as_deref(), Some("FG"));
        assert!(t.table().result.is_ok(), "{:?}", t.table().result);

        // Without a design profile there is nothing to offer, and the tab
        // does not silently use the existing ground.
        std::fs::remove_file(p.profile_path("Main", "FG")).unwrap();
        let mut t = tab();
        t.compute_for(&p, "Main");
        assert!(t.profiles.is_empty(), "{:?}", t.profiles.iter().map(|p| &p.name).collect::<Vec<_>>());
        let error = t.table().result.as_ref().unwrap_err();
        assert!(error.contains("no design profile"), "{error}");
    }

    /// Save is offered only with something to write: clean when opened (with
    /// or without a file), after Refresh and after a recalculation, on after
    /// an edit, off after the save and when the factors are put back.
    #[test]
    fn save_is_offered_only_with_changed_factors() {
        let (_dir, p) = project("draintab-dirty");
        let mut t = tab();
        t.compute_for(&p, "Main");
        assert!(!t.dirty() && !t.can_save(), "no file yet, defaults: clean");
        assert!(t.state_line().contains("| save off |"), "{}", t.state_line());
        t.cuts = None;
        t.compute_for(&p, "Main");
        assert!(!t.can_save(), "a refresh alone is not an edit");
        let defaults = t.settings;
        t.settings.text10 = 2.5;
        assert!(t.dirty() && t.can_save());
        assert!(t.state_line().contains("| save on |"), "{}", t.state_line());
        t.settings = defaults;
        assert!(!t.can_save(), "put back to what the file would hold");
        t.settings.text10 = 2.5;
        t.save_now(&p, "Main");
        assert!(!t.dirty() && !t.can_save(), "saved: clean again");
        // Another edit, then back to the saved value.
        t.settings.text9 = 0.5;
        assert!(t.can_save());
        t.settings.text9 = DrainageSettings::default().text9;
        assert!(!t.can_save());
        // A reopen reads the file and is clean.
        let mut again = tab();
        again.compute_for(&p, "Main");
        assert!(!again.can_save() && again.settings.text10 == 2.5);
    }

    /// A file that exists but cannot be read is reported, not taken for
    /// "not saved", and Save refuses to overwrite factors it cannot know.
    #[test]
    fn an_unreadable_file_is_reported_and_save_does_not_overwrite_it() {
        let (_dir, p) = project("draintab-unreadable");
        let file = p.drainage_path("Main");
        write_json(file.clone(), "{ not json".into());
        let mut t = tab();
        t.compute_for(&p, "Main");
        let error = t.load_error.as_deref().expect("the tab says why it cannot read the file");
        assert!(error.contains("Main.json"), "{error}");
        assert!(t.state_line().ends_with(&format!("unreadable: {error}")), "{}", t.state_line());
        t.settings = DrainageSettings { text9: 1.0, text10: 2.0 };
        t.save_now(&p, "Main");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json", "Save must not overwrite it");
        assert!(t.note.as_deref().is_some_and(|n| n.starts_with("Not saved")), "{:?}", t.note);
    }

    /// The Export CSV button's file, hand-checked: one row per reach, the
    /// stations as the table shows them, D and Q to two places and the cut
    /// sides as the table shows them. Nothing exists before the button.
    #[test]
    fn export_writes_the_reach_table_as_hand_checked() {
        let (_dir, p) = project("draintab-export");
        save_road_copy(&p);
        save_ground(&p);
        save_corridor(&p, "Main Road");
        let mut t = tab();
        t.sync(&p, "Main");
        t.settings = DrainageSettings { text9: 0.002, text10: 5.0 };
        t.compute_for(&p, "Main");
        let d: Drainage = t.table().result.as_ref().expect("the profile builds").clone();
        let path = p.drainage_report_path("Main");
        assert!(path.ends_with("reports/Main_Drainage.csv"), "{}", path.display());
        assert!(!path.exists(), "nothing is written before the button is pressed");
        t.export_report(&path, &d, true);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "from,to,d,q,cut_left,cut_right\n\
             0+100.000,0+200.000,100.00,1.00,cut,cut\n\
             0+200.000,0+300.000,100.00,1.00,cut,cut\n"
        );
        assert!(t.export_note.as_deref().is_some_and(|n| n.starts_with("Wrote")), "{:?}", t.export_note);
        assert!(t.state_line().contains("export wrote"), "{}", t.state_line());
    }

    /// The tab computes through the alignment ([`drainage_on`]): with a
    /// station equation at internal 250 shown as 1250, the profile's low
    /// point is shown as 1+300 and a cut section shown as 1250 (internal
    /// 250) is in the second reach, not outside both. The CSV agrees: the
    /// stations as displayed and the cut on the right only.
    #[test]
    fn a_station_equation_keeps_a_cut_section_in_its_reach_and_the_csv_agrees() {
        let (_dir, p) = project_with_equation("draintab-equation");
        let mut t = tab();
        t.sync(&p, "Main");
        // The cut sides as a corridor build gives them (displayed stations):
        // one section at 1250, in cut on the right. Cached, so the corridor
        // is not built again here.
        t.corridors = vec![CorridorData {
            name: "Main Road".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: Some("EG".into()),
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        }];
        t.corridor = Some(0);
        t.cuts = Some(("Main Road".into(), Ok(vec![SectionCut { station: 1250.0, left: false, right: true }])));
        t.compute_for(&p, "Main");
        let d = t.table().result.as_ref().expect("the profile builds");
        let st: Vec<f64> = d.points.iter().map(|pt| pt.station).collect();
        assert_eq!(st, vec![100.0, 200.0, 1300.0], "the points are shown at displayed stations");
        assert_eq!(d.reaches.len(), 2);
        let (first, second) = (&d.reaches[0], &d.reaches[1]);
        assert!((second.d - 100.0).abs() < 1e-9, "D is the true length: {second:?}");
        assert_eq!((first.left_cut, first.right_cut), (false, false), "the section is not in the first reach: {first:?}");
        assert_eq!((second.left_cut, second.right_cut), (false, true), "internal 250 is in the second reach: {second:?}");
        let csv = reaches_csv(d, true);
        assert!(csv.contains("0+200.000,1+300.000,100.00,0.68,-,cut\n"), "{csv}");
    }

    /// Without a corridor the cut sides are unknown, and the file says `-`
    /// rather than guessing. A table with no reach still has its header.
    #[test]
    fn export_writes_dashes_when_the_cut_sides_are_unknown() {
        let (_dir, p) = project("draintab-export-dashes");
        let mut t = tab();
        t.compute_for(&p, "Main");
        let d: Drainage = t.table().result.as_ref().expect("the profile builds").clone();
        let path = p.drainage_report_path("Main");
        t.export_report(&path, &d, false);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "from,to,d,q,cut_left,cut_right\n\
             0+100.000,0+200.000,100.00,0.68,-,-\n\
             0+200.000,0+300.000,100.00,0.68,-,-\n"
        );
        assert_eq!(reaches_csv(&Drainage { points: Vec::new(), reaches: Vec::new() }, true), "from,to,d,q,cut_left,cut_right\n");
    }

    #[test]
    fn another_alignment_starts_again() {
        let (_dir, p) = project("draintab-pick");
        let mut t = tab();
        t.sync(&p, "Main");
        t.settings.text9 = 0.01;
        t.export_confirm = Some(p.drainage_report_path("Main"));
        t.export_note = Some("Wrote x".into());
        t.sync(&p, "Main");
        assert_eq!(t.settings.text9, 0.01, "the same alignment keeps the edit");
        assert!(t.export_confirm.is_some() && t.export_note.is_some(), "and its pending export");
        t.sync(&p, "Other");
        // No profiles or corridors there: defaults, and no table yet.
        assert_eq!(t.settings, DrainageSettings::default());
        assert!(t.profiles.is_empty() && t.corridors.is_empty());
        assert!(t.export_confirm.is_none() && t.export_note.is_none(), "the other alignment drops its pending export");
        assert!(t.state_line().contains("drainage -"));
    }

    /// The two factors carry real names with their units, not the form's
    /// control names; no editor source shows those two names as a label
    /// or a control name any more. (The file's fields stay `text9` and
    /// `text10`, and so does the driven run's state line.)
    #[test]
    fn the_two_factors_have_real_names() {
        let src = include_str!("drainage_window.rs");
        for label in ["\"Rain intensity (m/h)\"", "\"Carriageway half-width (m)\""] {
            assert!(src.contains(label), "no label {label}");
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for old in [format!("\"Text{}\"", 9), format!("\"Text{}\"", 10)] {
                assert!(!text.contains(&old), "{} still shows {old}", path.display());
            }
        }
    }

    /// Ctrl+S does what Save does: the pane's `can_save` gates it, and
    /// `save_now` writes the factors.
    #[test]
    fn the_save_shortcut_writes_what_the_button_writes() {
        let (_dir, p) = project("draintab-ctrl-s");
        let mut t = tab();
        t.sync(&p, "Main");
        assert!(!t.can_save(), "nothing edited: Ctrl+S has nothing to write");
        t.settings.text10 = 3.5;
        assert!(t.can_save());
        t.save_now(&p, "Main");
        assert_eq!(load(&p, "Main").unwrap().map(|s| s.text10), Some(3.5));
        assert!(!t.can_save());
    }

    /// Hunt 5: Close, the window's own close and a pick of another
    /// alignment dropped the edited factors without asking. They ask now:
    /// Cancel stays, Discard edits goes on without writing, Save writes
    /// first.
    #[test]
    fn closing_or_switching_with_unsaved_factors_asks_first() {
        use crate::hunt5_tests::{has, Headless};
        let (_dir, p) = project("drainwin-leave");
        let pis = [Pi::new(Point::new(50.0, 0.0), None), Pi::new(Point::new(50.0, 400.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut app = DrainageApp::hunt_open(Project::new("P", &p.dir), Some("Main"));
        let side = app.names.iter().position(|n| n == "Side").unwrap();
        let main = app.picked.unwrap();
        let mut h = Headless::new();
        h.settle(&mut app, 3);
        // Clean: the close goes through.
        h.close(&mut app);
        assert!(app.close_now && app.leave.is_none());
        app.close_now = false;

        app.pane.settings.text10 = 3.5;
        assert!(app.pane.dirty());
        // The window's own close: held and asked. Cancel stays.
        h.close(&mut app);
        assert_eq!(app.leave, Some(LeaveTo::Close));
        assert!(!app.close_now && !h.closed && has("Close ask: Discard edits"));
        assert!(h.reads("Close Road Drainage?") && h.reads("The drainage factors of 'Main' have edits that are not saved."), "{:?}", h.texts);
        h.drive(&mut app, "press Close ask: Cancel").unwrap();
        assert!(app.leave.is_none() && app.pane.dirty() && !app.close_now);

        // Another alignment, Discard edits: shown, nothing written, clean.
        app.request(LeaveTo::Pick(side));
        assert_eq!(app.leave, Some(LeaveTo::Pick(side)));
        h.drive(&mut app, "press Close ask: Discard edits").unwrap();
        assert_eq!(app.picked, Some(side));
        assert!(!app.pane.dirty());
        assert_eq!(load(&p, "Main").unwrap(), None, "Discard edits writes nothing");

        // Back on Main, edited again; Save on the Close button writes and
        // closes.
        app.request(LeaveTo::Pick(main));
        h.settle(&mut app, 2);
        assert_eq!(app.picked, Some(main));
        app.pane.settings.text10 = 4.5;
        h.drive(&mut app, "press Close\npress Close ask: Save").unwrap();
        // The review first (answer 3d): nothing written, the window open.
        assert!(app.review.is_some() && !app.close_now && !h.closed);
        assert!(h.reads("Carriageway half-width: from 4.25 to 4.5 m"), "{:?}", h.texts);
        assert_eq!(load(&p, "Main").unwrap(), None, "the review writes nothing");
        h.drive(&mut app, "press Review: Save").unwrap();
        assert!(app.close_now && h.closed);
        assert_eq!(load(&p, "Main").unwrap().map(|s| s.text10), Some(4.5));
    }
}
