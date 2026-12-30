// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --reports`: the Report Creator. The project's report
//! templates (`reports/templates/<name>.json`) are listed on the left
//! (New, Copy, Rename, Delete); the open template's setup is in the middle,
//! in the composer's framed foldable sections: the template's name and
//! title, the data source and its parameters, the columns (a field or an
//! expression, each with its header, format, decimals, unit and total),
//! filters, sort keys, grouping and totals, and notes. On the right a live
//! preview shows the first rows and the totals as the report will read,
//! with every problem named inline (a bad expression names its column).
//! Save writes the template; Export CSV and Export HTML write the report
//! to the project's `reports/` and show the path.
//!
//! The window reads the project and writes only the template files and the
//! exported reports. The engine ([`civil_engine::report_creator`]) does the
//! work, so the preview is what `RD_REPORTRUN` writes.

use std::path::{Path, PathBuf};

use civil_engine::project::Project;
use civil_engine::report::{Agg, Line};
use civil_engine::report_creator::sources::{Format, ObjectKind, Param, Params, RowSet, SourceKind};
use civil_engine::report_creator::{self as rc, ColValue, ColumnDef, Filter, FilterOp, Place, Ran, SortKey, Template};
use civil_engine::report_sources::Meta;
use eframe::egui::{self, RichText};

use crate::ui_kit;
use crate::control::{self, Kind, Named};
use crate::drive::Driver;
use crate::{screenshot, theme};

/// The project's object names the source parameters offer.
#[derive(Debug, Clone, Default)]
struct Lists {
    aligns: Vec<String>,
    /// (corridor, its alignment).
    corridors: Vec<(String, String)>,
    surfaces: Vec<String>,
    point_groups: Vec<String>,
    /// (alignment, sample line group).
    sample_groups: Vec<(String, String)>,
}

impl Lists {
    fn of(p: &Project) -> Self {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let sample_groups = aligns.iter().flat_map(|a| p.sample_groups(a).into_iter().map(move |g| (a.clone(), g.name))).collect();
        Self {
            corridors: p.corridors().into_iter().map(|c| (c.name, c.alignment)).collect(),
            surfaces: p.surfaces().into_iter().map(|s| s.name).collect(),
            point_groups: p.points().map(|s| s.groups.into_iter().map(|g| g.name).collect()).unwrap_or_default(),
            sample_groups,
            aligns,
        }
    }
}

/// The typed text of the number parameters, kept as typed.
#[derive(Debug, Clone, Default, PartialEq)]
struct ParamTexts {
    from: String,
    to: String,
    step: String,
    swell: String,
    shrink: String,
    freehaul: String,
}

fn num_text(v: Option<f64>) -> String {
    v.map(|v| format!("{v}")).unwrap_or_default()
}

impl ParamTexts {
    fn of(p: &Params) -> Self {
        Self { from: num_text(p.from), to: num_text(p.to), step: num_text(p.step), swell: num_text(p.swell), shrink: num_text(p.shrink), freehaul: num_text(p.freehaul) }
    }
}

/// What waits on the unsaved-changes ask.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Open(String),
    New,
    Close,
}

pub struct ReportsApp {
    dir: PathBuf,
    project: Project,
    lists: Lists,
    names: Vec<String>,
    /// The file the open template was read from or last saved as.
    file: Option<String>,
    /// The name Save writes it under.
    name: String,
    t: Template,
    /// The template as last read or saved (`None`: never saved).
    saved: Option<Template>,
    texts: ParamTexts,
    /// The source rows, for the source and parameters they were read with.
    rows: Option<(SourceKind, Params, Result<RowSet, String>)>,
    /// The last run, for the template it ran.
    ran: Option<(Template, Ran)>,
    new_expr: String,
    new_header: String,
    add_field: usize,
    rename_to: Option<String>,
    /// The Rename box takes the keyboard, its name selected, on its next frame.
    rename_focus: bool,
    ask_delete: bool,
    pending: Option<Pending>,
    status: Option<(String, bool)>,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    /// The close ask was answered: let the next close through.
    allow_close: bool,
}

const NEW_NAME: &str = "New report";

impl ReportsApp {
    pub fn new(cc: &eframe::CreationContext<'_>, folder: PathBuf, open: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        theme::apply(&cc.egui_ctx);
        Self::open_folder(folder, open, shot)
    }

    /// The window on project `folder`, with no egui context (tests). A first
    /// visit writes the example templates.
    pub fn open_folder(folder: PathBuf, open: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_owned();
        let project = Project::new(&name, &folder);
        let mut status = None;
        match rc::write_examples_once(&folder) {
            Ok(w) if !w.is_empty() => status = Some((format!("Example templates written to reports/templates: {}. Copy one to make your own.", w.join(", ")), false)),
            Ok(_) => {}
            Err(e) => status = Some((e, true)),
        }
        let mut app = Self {
            lists: Lists::of(&project),
            names: rc::template_names(&folder),
            dir: folder,
            project,
            file: None,
            name: NEW_NAME.to_owned(),
            t: Template::new(NEW_NAME, SourceKind::AlignmentStations),
            saved: None,
            texts: ParamTexts::default(),
            rows: None,
            ran: None,
            new_expr: String::new(),
            new_header: String::new(),
            add_field: 0,
            rename_to: None,
            rename_focus: false,
            ask_delete: false,
            pending: None,
            status,
            screenshot: shot,
            drive: None,
            close_now: false,
            allow_close: false,
        };
        match open {
            Some(n) => match rc::load_template(&app.dir, n) {
                Ok(_) => app.load(n),
                Err(_) => {
                    app.new_template();
                    app.name = n.trim().to_owned();
                    app.t.title = app.name.clone();
                }
            },
            None => match app.names.first().cloned() {
                Some(n) => app.load(&n),
                None => app.new_template(),
            },
        }
        app
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    fn dirty(&self) -> bool {
        self.saved.as_ref() != Some(&self.t) || self.file.as_deref() != Some(self.name.as_str())
    }

    fn load(&mut self, name: &str) {
        match rc::load_template(&self.dir, name) {
            Ok((real, t)) => {
                self.texts = ParamTexts::of(&t.params);
                self.saved = Some(t.clone());
                self.t = t;
                self.name = real.clone();
                self.file = Some(real);
                self.rename_to = None;
                self.ask_delete = false;
                self.add_field = 0;
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn new_template(&mut self) {
        let name = rc::free_name(&self.dir, NEW_NAME);
        self.t = Template::new(&name, SourceKind::AlignmentStations).with_all_fields();
        self.texts = ParamTexts::default();
        self.name = name;
        self.file = None;
        self.saved = None;
        self.rename_to = None;
        self.ask_delete = false;
    }

    /// Ask first when there are unsaved changes.
    fn want(&mut self, what: Pending) {
        if self.dirty() {
            self.pending = Some(what);
            return;
        }
        self.go(what);
    }

    fn go(&mut self, what: Pending) {
        self.pending = None;
        match what {
            Pending::Open(n) => self.load(&n),
            Pending::New => self.new_template(),
            Pending::Close => {
                self.allow_close = true;
                self.close_now = true;
            }
        }
    }

    fn refresh_names(&mut self) {
        self.names = rc::template_names(&self.dir);
    }

    /// Save under the name field. A new name saves a copy; the file that
    /// was open stays.
    fn save(&mut self) -> Result<PathBuf, String> {
        let name = rc::check_name(&self.name)?;
        if self.file.as_deref().is_none_or(|f| !f.eq_ignore_ascii_case(&name)) {
            rc::name_free(&self.dir, &name)?;
        }
        let path = rc::save_template(&self.dir, &name, &self.t)?;
        self.name = name.clone();
        self.file = Some(name);
        self.saved = Some(self.t.clone());
        self.refresh_names();
        Ok(path)
    }

    fn do_save(&mut self) {
        self.status = Some(match self.save() {
            Ok(p) => (format!("Saved {}", p.display()), false),
            Err(e) => (format!("Not saved: {e}"), true),
        });
    }

    fn copy(&mut self) {
        let base = format!("{} copy", self.name.trim());
        let name = rc::free_name(&self.dir, &base);
        let mut t = self.t.clone();
        t.title = format!("{} (copy)", t.title);
        match rc::save_template(&self.dir, &name, &t) {
            Ok(_) => {
                self.refresh_names();
                self.load(&name);
                self.status = Some((format!("Copied to '{name}'"), false));
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn rename(&mut self, to: &str) {
        let Some(from) = self.file.clone() else {
            self.name = to.trim().to_owned();
            self.rename_to = None;
            return;
        };
        match rc::rename_template(&self.dir, &from, to) {
            Ok(_) => {
                self.refresh_names();
                self.file = Some(to.trim().to_owned());
                self.name = to.trim().to_owned();
                self.rename_to = None;
                self.status = Some((format!("Renamed '{from}' to '{}'", self.name), false));
            }
            Err(e) => self.status = Some((format!("Not renamed: {e}"), true)),
        }
    }

    fn delete(&mut self) {
        self.ask_delete = false;
        let Some(name) = self.file.clone() else {
            self.new_template();
            return;
        };
        match rc::delete_template(&self.dir, &name) {
            Ok(to) => {
                self.refresh_names();
                self.status = Some((format!("Deleted '{name}' (moved to {})", to.display()), false));
                match self.names.first().cloned() {
                    Some(n) => self.load(&n),
                    None => self.new_template(),
                }
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn meta(&self) -> Meta {
        Meta::new(&self.project.name, &civil_engine::report::today())
    }

    /// The source rows, read again when the source or its parameters
    /// changed (or after Reload).
    fn ensure_rows(&mut self) {
        let fresh = self.rows.as_ref().is_some_and(|(k, p, _)| *k == self.t.source && *p == self.t.params);
        if !fresh {
            // The engine's reason names a command; the window names its button.
            let r = rc::sources::load(&self.project, self.t.source, &self.t.params).map_err(|e| crate::ocs_path::name_the_buttons(&e));
            self.rows = Some((self.t.source, self.t.params.clone(), r));
            self.ran = None;
        }
    }

    /// The run of the template as it is now (the whole source; the preview
    /// shows its first rows).
    fn ensure_ran(&mut self) {
        self.ensure_rows();
        let Some((_, _, Ok(set))) = &self.rows else {
            self.ran = None;
            return;
        };
        if self.ran.as_ref().is_some_and(|(t, _)| *t == self.t) {
            return;
        }
        let mut ran = rc::run(&self.t, set, &self.meta(), None);
        // The source's notes (`The project has no parcels (…)`) name the
        // button, in the preview and in the exported file.
        for note in &mut ran.report.notes {
            *note = crate::ocs_path::name_the_buttons(note);
        }
        self.ran = Some((self.t.clone(), ran));
    }

    /// The field names of the source as read (or as it reads before data).
    fn field_names(&self) -> Vec<String> {
        match &self.rows {
            Some((_, _, Ok(set))) => set.fields.iter().map(|f| f.name.clone()).collect(),
            _ => rc::sources::fields_of(self.t.source).into_iter().map(|f| f.name).collect(),
        }
    }

    /// Export the full report as CSV or HTML to `reports/<name>`.
    fn export(&mut self, csv: bool) -> Result<PathBuf, String> {
        self.ensure_ran();
        if let Some((_, _, Err(e))) = &self.rows {
            return Err(e.clone());
        }
        let (_, ran) = self.ran.as_ref().ok_or("nothing to export")?;
        ran.check(&self.t)?;
        let mut r = ran.report.clone();
        r.header.insert(1, ("Template".into(), self.name.trim().to_owned()));
        let dir = self.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let stem = civil_engine::names::file_stem(self.name.trim());
        let path = dir.join(format!("{stem}.{}", if csv { "csv" } else { "html" }));
        civil_engine::project::write_atomic(&path, if csv { r.to_csv() } else { r.to_html() })?;
        Ok(path)
    }

    fn do_export(&mut self, csv: bool) {
        self.status = Some(match self.export(csv) {
            Ok(p) => (format!("Wrote {}", p.display()), false),
            Err(e) => (format!("Not exported: {e}"), true),
        });
    }

    /// One line of what the window shows; a driven run prints it at the end.
    fn state_line(&self) -> String {
        let rows = self.ran.as_ref().map_or(0, |(_, r)| r.report.len());
        let problems = self.ran.as_ref().map_or(0, |(_, r)| r.problems.len());
        format!("reports-window: {} | {} | columns {} | rows {rows} | problems {problems}{}", self.name, self.t.source.label(), self.t.columns.len(), if self.dirty() { " | unsaved" } else { "" })
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    /// The whole window inside `ui` (the driven test draws this).
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        self.ensure_ran();
        egui::Panel::top("reports-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::left("reports-list")
            .resizable(true)
            .default_size(230.0)
            .size_range(180.0..=360.0)
            .frame(theme::side_frame())
            .show(ui, |ui| self.template_list(ui));
        egui::Panel::right("reports-preview")
            .resizable(true)
            .default_size(520.0)
            .size_range(300.0..=1200.0)
            .frame(theme::content_frame())
            .show(ui, |ui| self.preview(ui));
        egui::CentralPanel::default()
            .frame(theme::content_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("reports-setup").auto_shrink([false, false]).show(ui, |ui| self.setup(ui));
            });
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::REPORTS);
            ui.separator();
            ui_kit::title_detail(ui, self.dir.display().to_string());
            if let Some((msg, err)) = &self.status {
                ui.separator();
                ui_kit::status(ui, crate::ocs_path::name_the_buttons(msg).as_str(), ui_kit::Tone::of_error(*err));
            }
        });
        if let Some(p) = self.pending.clone() {
            ui.add_space(theme::space::XS);
            ui_kit::notice(ui, ui_kit::Tone::Warning, |ui| {
                ui.label(RichText::new(format!("'{}' has unsaved changes.", self.name)).color(theme::WARNING));
                let go = match &p {
                    Pending::Close => "Save and close",
                    _ => "Save and go on",
                };
                if ui.add(ui_kit::primary_button(go)).named("Unsaved: Save").clicked() {
                    self.do_save();
                    if !self.dirty() {
                        self.go(p.clone());
                    }
                }
                if ui.button("Discard").named("Unsaved: Discard").clicked() {
                    self.go(p.clone());
                }
                if ui.button("Cancel").named("Unsaved: Cancel").clicked() {
                    self.pending = None;
                }
            });
        }
    }

    fn template_list(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Templates"));
        ui_kit::hint(ui, "reports/templates/ in the project");
        ui.add_space(theme::space::XS);
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("reports-names").max_height((ui.available_height() - 150.0).max(80.0)).show(ui, |ui| {
            for n in &self.names {
                let on = self.file.as_deref() == Some(n.as_str());
                if ui.add(egui::Button::selectable(on, n).truncate()).on_hover_text(n.as_str()).named(&format!("Template: {n}")).clicked() && !on {
                    open = Some(n.clone());
                }
            }
            if self.file.is_none() {
                ui.add(egui::Button::selectable(true, format!("{} (not saved)", self.name)).truncate());
            }
        });
        if let Some(n) = open {
            self.want(Pending::Open(n));
        }
        ui.separator();
        let has = self.file.is_some();
        let cells = [
            ui_kit::Cell { label: "New", name: "New template".into(), hover: "A new template on a source, every field a column", enabled: true, selected: None },
            ui_kit::Cell { label: "Copy", name: "Copy template".into(), hover: "Save a copy of this template and open it", enabled: true, selected: None },
            ui_kit::Cell { label: "Rename", name: "Rename template".into(), hover: "Rename this template's file", enabled: true, selected: None },
            ui_kit::Cell { label: "Delete", name: "Delete template".into(), hover: "Move this template to reports/templates/deleted/", enabled: true, selected: None },
        ];
        match ui_kit::even_buttons(ui, 90.0, &cells) {
            Some(0) => self.want(Pending::New),
            Some(1) => self.copy(),
            Some(2) => {
                self.rename_to = Some(self.name.clone());
                self.rename_focus = true;
            }
            Some(3) => self.ask_delete = true,
            _ => {}
        }
        if let Some(mut to) = self.rename_to.take() {
            ui.horizontal(|ui| {
                ui.label("Rename to");
                let response = control::seen_value(ui.text_edit_singleline(&mut to), "Rename to", Kind::Field, || to.clone());
                if std::mem::take(&mut self.rename_focus) {
                    crate::ui_kit::focus_selected(ui, &response, &to);
                }
            });
            let mut keep = true;
            ui.horizontal(|ui| {
                if ui.button("Rename").named("Rename: OK").clicked() {
                    keep = false;
                    self.rename(&to.clone());
                }
                if ui.button("Cancel").named("Rename: Cancel").clicked() {
                    keep = false;
                }
            });
            if keep && self.rename_to.is_none() {
                self.rename_to = Some(to);
            }
        }
        if self.ask_delete {
            let what = if has { format!("Delete '{}'?", self.name) } else { "Drop this unsaved template?".into() };
            ui.label(RichText::new(what).color(theme::WARNING));
            ui.horizontal(|ui| {
                if ui.add(ui_kit::danger_button("Delete")).named("Delete: OK").clicked() {
                    self.delete();
                }
                if ui.button("Cancel").named("Delete: Cancel").clicked() {
                    self.ask_delete = false;
                }
            });
        }
    }

    fn setup(&mut self, ui: &mut egui::Ui) {
        let badge = if self.dirty() { "unsaved" } else { "saved" };
        ui_kit::section(ui, "rc-template", "Template", badge, |ui| self.template_section(ui));
        ui_kit::section(ui, "rc-source", "Source", self.t.source.label(), |ui| self.source_section(ui));
        let n = self.t.columns.len().to_string();
        ui_kit::section(ui, "rc-columns", "Columns", &n, |ui| self.columns_section(ui));
        let n = self.t.filters.len().to_string();
        ui_kit::section(ui, "rc-filters", "Filters", &n, |ui| self.filters_section(ui));
        let n = self.t.sort.len().to_string();
        ui_kit::section(ui, "rc-sort", "Sort", &n, |ui| self.sort_section(ui));
        ui_kit::section(ui, "rc-groups", "Grouping and totals", "", |ui| self.group_section(ui));
        ui_kit::section(ui, "rc-notes", "Notes", "", |ui| self.notes_section(ui));
        ui.add_space(theme::space::LG);
    }

    fn template_section(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("rc-template-grid").num_columns(2).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
            ui.label("Name");
            let r = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY));
            control::seen_value(r, "Template name", Kind::Field, || self.name.clone());
            ui.end_row();
            ui.label("Title");
            let r = ui.add(egui::TextEdit::singleline(&mut self.t.title).desired_width(f32::INFINITY));
            control::seen_value(r, "Report title", Kind::Field, || self.t.title.clone());
            ui.end_row();
        });
        ui_kit::hint(ui, "Save writes reports/templates/<name>.json; a new name saves a copy. Exports go to reports/<name>.csv or .html.");
        let cells = [
            ui_kit::Cell { label: "Save", name: "Save".into(), hover: "Write the template (Ctrl+S)", enabled: true, selected: None },
            ui_kit::Cell { label: "Export CSV", name: "Export CSV".into(), hover: "Write the whole report as CSV to reports/", enabled: true, selected: None },
            ui_kit::Cell { label: "Export HTML", name: "Export HTML".into(), hover: "Write the whole report as a printable HTML page to reports/", enabled: true, selected: None },
            ui_kit::Cell { label: "Reload", name: "Reload data".into(), hover: "Read the project again (after a change in OCS)", enabled: true, selected: None },
        ];
        match ui_kit::even_buttons(ui, 90.0, &cells) {
            Some(0) => self.do_save(),
            Some(1) => self.do_export(true),
            Some(2) => self.do_export(false),
            Some(3) => {
                self.lists = Lists::of(&self.project);
                self.rows = None;
                self.ran = None;
            }
            _ => {}
        }
    }

    /// A choice among `options` (blank first: `blank` shown), writing the
    /// chosen name into `value`.
    fn name_combo(ui: &mut egui::Ui, id: &str, label: &str, blank: &str, options: &[String], value: &mut Option<String>) {
        let shown = value.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| blank.to_owned());
        ui.label(label);
        let mut pick: Option<Option<String>> = None;
        let combo = egui::ComboBox::from_id_salt(id).selected_text(shown.clone()).width(220.0).show_ui(ui, |ui| {
            if ui.selectable_label(value.is_none(), blank).named(&format!("{label}: {blank}")).clicked() {
                pick = Some(None);
            }
            for o in options {
                let on = value.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(o));
                if ui.selectable_label(on, o).named(&format!("{label}: {o}")).clicked() {
                    pick = Some(Some(o.clone()));
                }
            }
        });
        control::seen_value(combo.response, label, Kind::Button, || shown);
        if let Some(p) = pick {
            *value = p;
        }
        ui.end_row();
    }

    fn num_row(ui: &mut egui::Ui, label: &str, hint: &str, text: &mut String, out: &mut Option<f64>, parse: fn(&str) -> Option<f64>) {
        ui.label(label);
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(120.0));
            let r = control::seen_value(r, label, Kind::Field, || text.clone());
            if r.changed() || (out.is_some() && text.trim().is_empty()) {
                *out = if text.trim().is_empty() { None } else { parse(text) };
            }
            if !text.trim().is_empty() && parse(text).is_none() {
                ui.label(RichText::new("not a number").color(theme::DANGER));
            }
        });
        ui.end_row();
    }

    fn source_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Source");
            let mut pick = None;
            let combo = egui::ComboBox::from_id_salt("rc-source-kind").selected_text(self.t.source.label()).width(240.0).show_ui(ui, |ui| {
                for k in SourceKind::ALL {
                    if ui.selectable_label(self.t.source == k, k.label()).named(&format!("Source: {}", k.label())).clicked() {
                        pick = Some(k);
                    }
                }
            });
            control::seen_value(combo.response, "Source", Kind::Button, || self.t.source.label().to_owned());
            if let Some(k) = pick.filter(|k| *k != self.t.source) {
                self.set_source(k);
            }
        });
        ui_kit::hint(ui, &crate::ocs_path::name_the_buttons(self.t.source.row_is()));
        let kind = self.t.source;
        let lists = self.lists.clone();
        egui::Grid::new("rc-params").num_columns(2).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
            let p = &mut self.t.params;
            match kind.object() {
                ObjectKind::Alignment => Self::name_combo(ui, "rc-object", "Alignment", "(the only one)", &lists.aligns, &mut p.object),
                ObjectKind::Corridor => {
                    let names: Vec<String> = lists.corridors.iter().map(|c| c.0.clone()).collect();
                    Self::name_combo(ui, "rc-object", "Corridor", "(the only one)", &names, &mut p.object)
                }
                ObjectKind::None => {}
            }
            if kind.uses(Param::Range) {
                Self::num_row(ui, "From station", "start", &mut self.texts.from, &mut p.from, crate::super_window::parse_station);
                Self::num_row(ui, "To station", "end", &mut self.texts.to, &mut p.to, crate::super_window::parse_station);
            }
            if kind.uses(Param::Step) {
                Self::num_row(ui, "Step (m)", "10", &mut self.texts.step, &mut p.step, |t| t.trim().parse::<f64>().ok().filter(|v| *v > 0.0));
            }
            let on = p.object.clone().filter(|o| !o.is_empty()).or_else(|| (lists.aligns.len() == 1).then(|| lists.aligns[0].clone()));
            if kind.uses(Param::Group) {
                if kind == SourceKind::Points {
                    Self::name_combo(ui, "rc-group", "Point group", "(all points)", &lists.point_groups, &mut p.group);
                } else {
                    let groups: Vec<String> = lists.sample_groups.iter().filter(|(a, _)| on.as_deref().is_none_or(|o| a.eq_ignore_ascii_case(o))).map(|(_, g)| g.clone()).collect();
                    Self::name_combo(ui, "rc-group", "Sample lines", "(the only group)", &groups, &mut p.group);
                }
            }
            if kind.uses(Param::Corridor) {
                let names: Vec<String> = lists.corridors.iter().filter(|(_, a)| on.as_deref().is_none_or(|o| a.eq_ignore_ascii_case(o))).map(|c| c.0.clone()).collect();
                Self::name_combo(ui, "rc-corridor", "Corridor", "(the only one)", &names, &mut p.corridor);
            }
            if kind.uses(Param::Surface) {
                let blank = if kind == SourceKind::SectionPoints { "(every surface)" } else { "(the corridor's target)" };
                Self::name_combo(ui, "rc-surface", "Surface", blank, &lists.surfaces, &mut p.surface);
            }
            if kind.uses(Param::Alignment) {
                Self::name_combo(ui, "rc-alignment", "Station/offset from", "(none)", &lists.aligns, &mut p.alignment);
            }
            if kind.uses(Param::Haul) {
                let pos = |t: &str| t.trim().parse::<f64>().ok().filter(|v| *v > 0.0);
                Self::num_row(ui, "Swell", "1.0", &mut self.texts.swell, &mut p.swell, pos);
                Self::num_row(ui, "Shrink", "1.0", &mut self.texts.shrink, &mut p.shrink, pos);
                Self::num_row(ui, "Free haul (m)", "none", &mut self.texts.freehaul, &mut p.freehaul, pos);
            }
        });
        if let Some((_, _, Err(e))) = &self.rows {
            ui.label(RichText::new(format!("The source does not load: {e}")).color(theme::DANGER));
        }
    }

    /// A new source: its own parameters cleared of what it does not take,
    /// and every field of it as a column when the template had only the
    /// old source's fields.
    fn set_source(&mut self, k: SourceKind) {
        let old: Vec<String> = rc::sources::fields_of(self.t.source).into_iter().map(|f| f.name).collect();
        let only_fields = self.t.columns.iter().all(|c| matches!(&c.value, ColValue::Field(f) if old.contains(f)));
        let keep_object = self.t.source.object() == k.object();
        self.t.source = k;
        if !keep_object {
            self.t.params.object = None;
        }
        if only_fields {
            self.t.columns = Template::new("", k).with_all_fields().columns;
        }
        self.add_field = 0;
    }

    fn columns_section(&mut self, ui: &mut egui::Ui) {
        let problems: Vec<(usize, String)> = self.ran.as_ref().map(|(_, r)| r.problems.iter().filter_map(|p| if let Place::Column(k) = p.place { Some((k, p.message.clone())) } else { None }).collect()).unwrap_or_default();
        let fields = self.field_names();
        let n = self.t.columns.len();
        let mut action: Option<(usize, i32)> = None; // (column, -1 up / +1 down / 0 remove)
        for k in 0..n {
            let c = &mut self.t.columns[k];
            let no = k + 1;
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{no}.")).strong());
                let r = ui.add(egui::TextEdit::singleline(&mut c.header).desired_width(140.0).hint_text("header"));
                control::seen_value(r, &format!("Column {no} header"), Kind::Field, || c.header.clone());
                match &mut c.value {
                    ColValue::Field(f) => {
                        let shown = f.clone();
                        let mut pick = None;
                        let combo = egui::ComboBox::from_id_salt(("rc-col-field", k)).selected_text(shown.clone()).width(160.0).show_ui(ui, |ui| {
                            for name in &fields {
                                if ui.selectable_label(name == f, name).named(&format!("Column {no} field: {name}")).clicked() {
                                    pick = Some(name.clone());
                                }
                            }
                        });
                        control::seen_value(combo.response, &format!("Column {no} field"), Kind::Button, || shown);
                        if let Some(p) = pick {
                            *f = p;
                        }
                    }
                    ColValue::Expr(e) => {
                        let r = ui.add(egui::TextEdit::singleline(e).desired_width(200.0).code_editor().hint_text("expression"));
                        control::seen_value(r, &format!("Column {no} expression"), Kind::Field, || e.clone());
                    }
                }
                if ui.add_enabled(k > 0, egui::Button::new("\u{23F6}").small()).on_hover_text("Move up").named(&format!("Column {no} up")).clicked() {
                    action = Some((k, -1));
                }
                if ui.add_enabled(k + 1 < n, egui::Button::new("\u{23F7}").small()).on_hover_text("Move down").named(&format!("Column {no} down")).clicked() {
                    action = Some((k, 1));
                }
                if ui_kit::icon_button(ui, ui_kit::DELETE_ICON, "Remove this column", &format!("Remove column {no}")) {
                    action = Some((k, 0));
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(theme::space::XL);
                let shown = c.format.map_or("(own format)", |f| f.label()).to_owned();
                let mut pick: Option<Option<Format>> = None;
                let combo = egui::ComboBox::from_id_salt(("rc-col-format", k)).selected_text(shown.clone()).width(110.0).show_ui(ui, |ui| {
                    if ui.selectable_label(c.format.is_none(), "(own format)").named(&format!("Column {no} format: own")).clicked() {
                        pick = Some(None);
                    }
                    for f in Format::ALL {
                        if ui.selectable_label(c.format == Some(f), f.label()).named(&format!("Column {no} format: {}", f.label())).clicked() {
                            pick = Some(Some(f));
                        }
                    }
                });
                control::seen_value(combo.response, &format!("Column {no} format"), Kind::Button, || shown);
                if let Some(p) = pick {
                    c.format = p;
                }
                ui.label("dec");
                let shown = c.decimals.map_or("own".to_owned(), |d| d.to_string());
                let mut dpick: Option<Option<u8>> = None;
                let combo = egui::ComboBox::from_id_salt(("rc-col-dec", k)).selected_text(shown.clone()).width(54.0).show_ui(ui, |ui| {
                    if ui.selectable_label(c.decimals.is_none(), "own").named(&format!("Column {no} decimals: own")).clicked() {
                        dpick = Some(None);
                    }
                    for d in 0..=6u8 {
                        if ui.selectable_label(c.decimals == Some(d), d.to_string()).named(&format!("Column {no} decimals: {d}")).clicked() {
                            dpick = Some(Some(d));
                        }
                    }
                });
                control::seen_value(combo.response, &format!("Column {no} decimals"), Kind::Button, || shown);
                if let Some(p) = dpick {
                    c.decimals = p;
                }
                ui.label("unit");
                let mut unit = c.unit.clone().unwrap_or_default();
                let r = ui.add(egui::TextEdit::singleline(&mut unit).desired_width(40.0).hint_text("own"));
                if control::seen_value(r, &format!("Column {no} unit"), Kind::Field, || unit.clone()).changed() {
                    c.unit = (!unit.trim().is_empty()).then(|| unit.trim().to_owned());
                }
                ui.label("total");
                let shown = c.total.map_or("none", |a| a.label()).to_owned();
                let mut tpick: Option<Option<Agg>> = None;
                let combo = egui::ComboBox::from_id_salt(("rc-col-total", k)).selected_text(shown.clone()).width(64.0).show_ui(ui, |ui| {
                    if ui.selectable_label(c.total.is_none(), "none").named(&format!("Column {no} total: none")).clicked() {
                        tpick = Some(None);
                    }
                    for a in Agg::ALL {
                        if ui.selectable_label(c.total == Some(a), a.label()).named(&format!("Column {no} total: {}", a.label())).clicked() {
                            tpick = Some(Some(a));
                        }
                    }
                });
                control::seen_value(combo.response, &format!("Column {no} total"), Kind::Button, || shown);
                if let Some(p) = tpick {
                    c.total = p;
                }
            });
            for (_, m) in problems.iter().filter(|(j, _)| *j == k) {
                ui.label(RichText::new(format!("    {m}")).color(theme::DANGER));
            }
            ui.add_space(theme::space::XXS);
        }
        if let Some((k, d)) = action {
            match d {
                0 => {
                    self.t.columns.remove(k);
                }
                -1 => self.t.columns.swap(k, k - 1),
                _ => self.t.columns.swap(k, k + 1),
            }
        }
        ui.separator();
        ui_kit::sub_heading(ui, "Add a column");
        ui.horizontal(|ui| {
            let shown = fields.get(self.add_field).cloned().unwrap_or_default();
            let mut pick = None;
            let combo = egui::ComboBox::from_id_salt("rc-add-field").selected_text(shown.clone()).width(180.0).show_ui(ui, |ui| {
                for (i, name) in fields.iter().enumerate() {
                    if ui.selectable_label(i == self.add_field, name).named(&format!("New field: {name}")).clicked() {
                        pick = Some(i);
                    }
                }
            });
            control::seen_value(combo.response, "New field", Kind::Button, || shown.clone());
            if let Some(i) = pick {
                self.add_field = i;
            }
            if ui.add_enabled(!shown.is_empty(), egui::Button::new("Add field")).named("Add field column").clicked() {
                self.t.columns.push(ColumnDef::field(&shown, &shown));
            }
        });
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.new_header).desired_width(110.0).hint_text("header"));
            control::seen_value(r, "New column header", Kind::Field, || self.new_header.clone());
            let r = ui.add(egui::TextEdit::singleline(&mut self.new_expr).desired_width(200.0).code_editor().hint_text("[FG Elevation] - [EG Elevation]"));
            control::seen_value(r, "New expression", Kind::Field, || self.new_expr.clone());
            if ui.add_enabled(!self.new_expr.trim().is_empty(), egui::Button::new("Add expression")).named("Add expression column").clicked() {
                let header = if self.new_header.trim().is_empty() { self.new_expr.trim().to_owned() } else { self.new_header.trim().to_owned() };
                self.t.columns.push(ColumnDef::expr(&header, self.new_expr.trim()).with_format(Format::Number, None));
                self.new_expr.clear();
                self.new_header.clear();
            }
        });
        ui_kit::hint(ui, "Expressions: + - * / ^ %, = != < <= > >=, and or not, & joins text; [Field Name] for names with spaces (or _ for the spaces); earlier column headers too.");
        ui_kit::hint(ui, format!("Functions: {}.", civil_engine::report_creator::expr::FUNCTIONS));
    }

    fn filters_section(&mut self, ui: &mut egui::Ui) {
        let problems: Vec<(usize, String)> = self.ran.as_ref().map(|(_, r)| r.problems.iter().filter_map(|p| if let Place::Filter(k) = p.place { Some((k, p.message.clone())) } else { None }).collect()).unwrap_or_default();
        ui_kit::hint(ui, "Rows pass when every filter holds (AND). A filter names a source field or a column header.");
        let mut remove = None;
        for (k, f) in self.t.filters.iter_mut().enumerate() {
            let no = k + 1;
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut f.field).desired_width(140.0).hint_text("field"));
                control::seen_value(r, &format!("Filter {no} field"), Kind::Field, || f.field.clone());
                let shown = f.op.label().to_owned();
                let mut pick = None;
                let combo = egui::ComboBox::from_id_salt(("rc-filter-op", k)).selected_text(shown.clone()).width(90.0).show_ui(ui, |ui| {
                    for op in FilterOp::ALL {
                        if ui.selectable_label(f.op == op, op.label()).named(&format!("Filter {no} op: {}", op.label())).clicked() {
                            pick = Some(op);
                        }
                    }
                });
                control::seen_value(combo.response, &format!("Filter {no} op"), Kind::Button, || shown);
                if let Some(p) = pick {
                    f.op = p;
                }
                if f.op.has_value() {
                    let r = ui.add(egui::TextEdit::singleline(&mut f.value).desired_width(110.0).hint_text("value"));
                    control::seen_value(r, &format!("Filter {no} value"), Kind::Field, || f.value.clone());
                }
                if ui_kit::icon_button(ui, ui_kit::DELETE_ICON, "Remove this filter", &format!("Remove filter {no}")) {
                    remove = Some(k);
                }
            });
            for (_, m) in problems.iter().filter(|(j, _)| *j == k) {
                ui.label(RichText::new(format!("    {m}")).color(theme::DANGER));
            }
        }
        if let Some(k) = remove {
            self.t.filters.remove(k);
        }
        if ui.button("Add filter").named("Add filter").clicked() {
            self.t.filters.push(Filter::default());
        }
    }

    fn sort_section(&mut self, ui: &mut egui::Ui) {
        let problems: Vec<(usize, String)> = self.ran.as_ref().map(|(_, r)| r.problems.iter().filter_map(|p| if let Place::Sort(k) = p.place { Some((k, p.message.clone())) } else { None }).collect()).unwrap_or_default();
        ui_kit::hint(ui, "Sorted by the first key, ties by the next. Numbers sort as numbers, text ignoring case, empty last.");
        let mut remove = None;
        for (k, s) in self.t.sort.iter_mut().enumerate() {
            let no = k + 1;
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut s.field).desired_width(160.0).hint_text("field or column"));
                control::seen_value(r, &format!("Sort {no} field"), Kind::Field, || s.field.clone());
                let r = ui.checkbox(&mut s.desc, "descending");
                control::seen_value(r, &format!("Sort {no} descending"), Kind::Button, || s.desc.to_string());
                if ui_kit::icon_button(ui, ui_kit::DELETE_ICON, "Remove this key", &format!("Remove sort {no}")) {
                    remove = Some(k);
                }
            });
            for (_, m) in problems.iter().filter(|(j, _)| *j == k) {
                ui.label(RichText::new(format!("    {m}")).color(theme::DANGER));
            }
        }
        if let Some(k) = remove {
            self.t.sort.remove(k);
        }
        if ui.button("Add sort key").named("Add sort key").clicked() {
            self.t.sort.push(SortKey::default());
        }
    }

    fn group_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Group by");
            let mut g = self.t.group_by.clone().unwrap_or_default();
            let r = ui.add(egui::TextEdit::singleline(&mut g).desired_width(160.0).hint_text("(no groups)"));
            if control::seen_value(r, "Group by", Kind::Field, || g.clone()).changed() {
                self.t.group_by = (!g.trim().is_empty()).then(|| g.clone());
            }
        });
        if let Some(m) = self.ran.as_ref().and_then(|(_, r)| r.problems.iter().find(|p| p.place == Place::Group).map(|p| p.message.clone())) {
            ui.label(RichText::new(m).color(theme::DANGER));
        }
        let r = ui.checkbox(&mut self.t.subtotals, "Subtotal after each group");
        control::seen_value(r, "Subtotals", Kind::Button, || self.t.subtotals.to_string());
        let r = ui.checkbox(&mut self.t.totals, "Grand total at the end");
        control::seen_value(r, "Grand total", Kind::Button, || self.t.totals.to_string());
        ui_kit::hint(ui, "Totals take the columns with a total (sum, min, max, avg or count) under Columns.");
    }

    fn notes_section(&mut self, ui: &mut egui::Ui) {
        let mut text = self.t.notes.join("\n");
        let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(2).desired_width(f32::INFINITY).hint_text("Lines printed under the table"));
        if control::seen_value(r, "Notes", Kind::Field, || text.clone()).changed() {
            self.t.notes = text.lines().map(str::to_owned).filter(|l| !l.trim().is_empty()).collect();
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Preview"));
        if let Some((_, _, Err(e))) = &self.rows {
            ui.label(RichText::new(format!("The source does not load: {e}")).color(theme::DANGER));
            return;
        }
        let Some((_, ran)) = &self.ran else { return };
        let r = &ran.report;
        ui_kit::hint(ui, format!("{} of {} {}; the first {} lines are shown, with the totals.", r.len(), civil_engine::format::plural(ran.source_rows, "source row"), civil_engine::format::one_or(r.len(), "passes", "pass"), rc::PREVIEW_ROWS));
        for p in &ran.problems {
            ui.label(RichText::new(p.text(&self.t)).color(theme::DANGER));
        }
        let bad: Vec<usize> = ran.problems.iter().filter_map(|p| if let Place::Column(k) = p.place { Some(k) } else { None }).collect();
        let heads = r.headings();
        let lines = r.lines();
        let total = lines.iter().rposition(|l| matches!(l, Line::Total(_)));
        let mut shown: Vec<&Line> = lines.iter().take(rc::PREVIEW_ROWS).collect();
        if let Some(t) = total.filter(|t| *t >= rc::PREVIEW_ROWS) {
            shown.push(&lines[t]);
        }
        control::table("Preview", &heads.iter().map(String::as_str).collect::<Vec<_>>(), || {
            shown
                .iter()
                .map(|l| match l {
                    Line::Group(g) => vec![g.clone()],
                    Line::Row(c) | Line::Subtotal(c) | Line::Total(c) => c.clone(),
                })
                .collect()
        });
        ui.add_space(theme::space::XS);
        egui::ScrollArea::both().id_salt("rc-preview").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("rc-preview-grid").striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for (k, h) in heads.iter().enumerate() {
                    let text = RichText::new(h).strong().color(if bad.contains(&k) { theme::DANGER } else { theme::PRIMARY });
                    let resp = ui.label(text);
                    if let Some(p) = ran.problems.iter().find(|p| p.place == Place::Column(k)) {
                        resp.on_hover_text(&p.message);
                    }
                }
                ui.end_row();
                for l in &shown {
                    match l {
                        Line::Group(g) => {
                            ui.label(RichText::new(g).strong().color(theme::WARNING));
                        }
                        Line::Row(c) => {
                            for v in c {
                                ui.label(RichText::new(v).monospace());
                            }
                        }
                        Line::Subtotal(c) | Line::Total(c) => {
                            for v in c {
                                ui.label(RichText::new(v).monospace().strong());
                            }
                        }
                    }
                    ui.end_row();
                }
            });
            for n in &r.notes {
                ui.label(RichText::new(n).color(theme::TEXT_DIM));
            }
        });
    }
}

impl eframe::App for ReportsApp {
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
                self.allow_close = true;
                self.close_now = true;
            }
        }
        if self.drive.as_ref().is_some_and(Driver::finished) {
            self.drive = None;
            self.allow_close = true;
            self.close_now = true;
            println!("{}", self.state_line());
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.do_save();
        }
        // The title bar's X with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        self.draw(ui);
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The project folder's name, for the window title.
pub fn title(folder: &Path) -> String {
    format!("{} — {}", crate::ui_kit::window_name::REPORTS, folder.file_name().and_then(|n| n.to_str()).unwrap_or("project"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::Script;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::test_support::TempDir;
    use civil_engine::Point;

    /// A project with one alignment, "Main", east 0-100.
    fn project(tag: &str) -> TempDir {
        let t = TempDir::new(tag);
        let p = Project::new("P", t.path());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        t
    }

    /// Run `script` against the window headless, frame by frame, as the
    /// real window's raw input hook would.
    /// Each step waits a few frames first, so a click lands on the layout
    /// the last step left (an added row moves what is below it).
    fn drive(app: &mut ReportsApp, script: &str) {
        let script: String = script.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("wait 0.15\n{l}\n")).collect();
        let script = Script::parse(Path::new("/scripts/rc.txt"), &script).unwrap();
        let ctx = egui::Context::default();
        let mut driver = Driver::new(script);
        control::enable_registry();
        let mut time = 0.0_f64;
        for _ in 0..2000 {
            if driver.finished() {
                break;
            }
            // Tall, so every section is in view without scrolling.
            let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 3000.0))), time: Some(time), ..Default::default() };
            driver.tick(&ctx, &mut raw);
            time += 1.0 / 30.0;
            let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
            output.textures_delta.clear();
        }
        assert!(driver.finished(), "the script stopped at line {:?}", driver.current_line());
    }

    #[test]
    fn a_first_visit_writes_the_examples_and_opens_the_first() {
        let t = project("rc-window-open");
        let app = ReportsApp::open_folder(t.path().to_path_buf(), None, None);
        assert_eq!(app.names.len(), 4);
        assert_eq!(app.file.as_deref(), Some("Example - Corridor top width"));
        assert!(!app.dirty());
        assert!(app.status.as_ref().is_some_and(|s| s.0.contains("Example templates written")));
        // --open of a new name starts a new template of that name.
        let app = ReportsApp::open_folder(t.path().to_path_buf(), Some("Fresh one"), None);
        assert_eq!((app.name.as_str(), app.file.as_deref()), ("Fresh one", None));
        assert!(app.dirty());
        let app = ReportsApp::open_folder(t.path().to_path_buf(), Some("example_-_points_near_alignment"), None);
        assert_eq!(app.file.as_deref(), Some("Example - Points near alignment"));
    }

    #[test]
    fn a_driven_window_builds_a_template_saves_it_and_exports() {
        let t = project("rc-window-drive");
        let mut app = ReportsApp::open_folder(t.path().to_path_buf(), None, None);
        drive(
            &mut app,
            "press New template\n\
             press Template name\n\
             key ctrl+a\n\
             type Every 25\n\
             press Step (m)\n\
             type 25\n\
             press Remove column 9\n\
             press Remove column 8\n\
             press New column header\n\
             type Half E\n\
             press New expression\n\
             type round(Easting / 2, 1)\n\
             press Add expression column\n\
             press Add filter\n\
             press Filter 1 field\n\
             type Easting\n\
             press Filter 1 op\n\
             press Filter 1 op: <=\n\
             press Filter 1 value\n\
             type 50\n\
             press Grand total\n\
             press Column 8 total\n\
             press Column 8 total: sum\n\
             press Save\n\
             press Export CSV\n",
        );
        assert!(app.status.as_ref().is_some_and(|s| !s.1), "{:?} {}", app.status, app.state_line());
        let path = rc::templates_dir(t.path()).join("Every 25.json");
        let (name, saved) = rc::load_template(t.path(), "Every 25").unwrap();
        assert_eq!(name, "Every 25", "{}", path.display());
        assert_eq!(saved.params.step, Some(25.0));
        assert_eq!(saved.columns.len(), 8, "{:?}", saved.columns);
        assert_eq!(saved.columns[7], ColumnDef::expr("Half E", "round(Easting / 2, 1)").with_format(Format::Number, None).with_total(Agg::Sum));
        assert_eq!(saved.filters, [Filter { field: "Easting".into(), op: FilterOp::Le, value: "50".into() }]);
        assert!(saved.totals);
        assert!(!app.dirty());
        // The export: stations 0, 25, 50 pass the filter; Half E sums 37.5.
        let csv = std::fs::read_to_string(t.path().join("reports").join("Every 25.csv")).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "Station,Northing (m),Easting (m),Bearing,Element,Radius (m),Design Speed (km/h),Half E");
        assert_eq!(lines.len(), 7, "the heading, three rows, the total, a blank, then the superelevation note: {csv}");
        assert!(lines[1].starts_with("0+000.00,0.000,0.000,") && lines[3].starts_with("0+050.00,"), "{csv}");
        assert_eq!(lines[4], "Total,,,,,,,37.500");
        // The engine's note names the button, not a command to remember
        // (user, 2026-12-01), in the file and in the preview.
        assert!(lines[6].contains("The alignment has no superelevation (Road Design › Superelevation › Calculate › Calculate Superelevation)") && !csv.contains("RD_"), "{csv}");
        assert!(app.ran.as_ref().unwrap().1.report.notes.iter().all(|n| !n.contains("RD_")));
    }

    #[test]
    fn a_bad_expression_is_named_in_the_preview_and_export_refuses() {
        let t = project("rc-window-bad");
        let mut app = ReportsApp::open_folder(t.path().to_path_buf(), Some("Bad"), None);
        app.t.columns.push(ColumnDef::expr("Broken", "Easting *"));
        app.ensure_ran();
        let (_, ran) = app.ran.as_ref().unwrap();
        assert_eq!(ran.problems[0].text(&app.t), "column 10 'Broken': the expression ends too soon");
        assert!(app.export(true).unwrap_err().contains("column 10 'Broken'"));
        // A source that does not load says why, and the preview shows it.
        app.set_source(SourceKind::CorridorPoints);
        app.ensure_ran();
        assert!(matches!(&app.rows, Some((_, _, Err(e))) if e.contains("no corridors")), "{:?}", app.rows.as_ref().map(|r| r.2.is_ok()));
        // Its reason names the button that makes one.
        assert!(matches!(&app.rows, Some((_, _, Err(e))) if e.ends_with(&format!("has no corridors ({})", crate::ocs_path::CREATE_CORRIDOR.path()))), "{:?}", app.rows.as_ref().map(|r| r.2.as_ref().err()));
        assert!(app.ran.is_none());
    }

    #[test]
    fn copy_rename_and_delete() {
        let t = project("rc-window-files");
        let mut app = ReportsApp::open_folder(t.path().to_path_buf(), Some("Example - Points near alignment"), None);
        app.copy();
        assert_eq!(app.file.as_deref(), Some("Example - Points near alignment copy"));
        app.rename("Near points");
        assert_eq!(app.file.as_deref(), Some("Near points"));
        assert!(app.names.contains(&"Near points".to_owned()) && !app.names.iter().any(|n| n.ends_with(" copy")));
        app.rename("Example - Corridor top width");
        assert!(app.status.as_ref().unwrap().0.contains("already exists"));
        app.delete();
        assert!(!app.names.contains(&"Near points".to_owned()));
        assert_eq!(app.names.len(), 4);
        // Unsaved changes ask before another template opens.
        app.t.title.push('!');
        app.want(Pending::Open("Example - Earthwork by station".into()));
        assert_eq!(app.pending, Some(Pending::Open("Example - Earthwork by station".into())));
        app.go(Pending::Open("Example - Earthwork by station".into()));
        assert_eq!(app.file.as_deref(), Some("Example - Earthwork by station"));
        // Save under a taken name is refused; a new name saves a copy.
        app.name = "Example - Corridor top width".into();
        assert!(app.save().unwrap_err().contains("already exists"));
        app.name = "Mine".into();
        app.save().unwrap();
        assert!(app.names.contains(&"Mine".to_owned()) && app.names.contains(&"Example - Earthwork by station".to_owned()));
    }
}
