// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --hydraulics`: the HCanales-style hydraulics calculator.
//! On the left the calculation picker (normal depth, critical depth,
//! channel design, specific energy, hydraulic jump, gradually varied flow,
//! section properties) and the project's saved calculations; in the middle
//! the inputs in the composer's framed foldable sections (the calculation,
//! the section and its shape, the flow); on the right the live results
//! table, a drawing of the section with the water level and the yn / yc
//! lines, the calculation's chart and, for a profile, its table.
//!
//! Every input is a typed field; a bad value is named beside it and the
//! results say which field to fix. An irregular section is typed as
//! station, elevation lines, or sampled from a project cross section
//! (alignment, sample line group, station, surface).
//!
//! The window reads the project and writes only saved calculations
//! (`hydraulics/calcs/<name>.json`) and exports (`reports/`). The engine
//! ([`civil_engine::hydraulics::calc`]) does the work, so the window, its
//! export and the Report Creator's `Hydraulic calcs` source agree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use civil_engine::hydraulics::calc::{compute, Calc, CalcKind, Chart, DesignMode, Drawing, GvfMethod, Input, Output, ShapeKind, Style, Val, WeirMode, XsSource};
use civil_engine::hydraulics::culvert::InletType;
use civil_engine::hydraulics::transition::TransitionType;
use civil_engine::hydraulics::weir::WeirKind;
use civil_engine::hydraulics::calc_out as out;
use civil_engine::project::Project;
use eframe::egui::{self, Pos2, RichText};

use crate::ui_kit;
use crate::control::{self, Kind, Named};
use crate::drive::Driver;
use crate::{screenshot, theme};

/// The project's names the cross-section picker offers (read when an
/// irregular section is first shown: surfaces can be large).
#[derive(Debug, Clone, Default)]
struct Lists {
    aligns: Vec<String>,
    /// (alignment, sample line group, its stations).
    groups: Vec<(String, String, Vec<f64>)>,
    surfaces: Vec<String>,
}

impl Lists {
    fn of(p: &Project) -> Self {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let mut groups = Vec::new();
        for a in &aligns {
            let al = p.alignment(a).ok().and_then(|d| civil_engine::alignment::Alignment::new(&d).ok());
            for g in p.sample_groups(a) {
                let st = al.as_ref().and_then(|al| g.stations(al).ok()).unwrap_or_default();
                groups.push((a.clone(), g.name, st));
            }
        }
        Self { surfaces: p.surfaces().into_iter().map(|s| s.name).collect(), groups, aligns }
    }
}

/// The cross-section picker's choices, as typed.
#[derive(Debug, Clone, Default, PartialEq)]
struct XsForm {
    alignment: Option<String>,
    group: Option<String>,
    station: String,
    surface: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Open(String),
    New,
    Close,
}

pub struct HydroApp {
    dir: Option<PathBuf>,
    project: Option<Project>,
    lists: Option<Lists>,
    names: Vec<String>,
    /// The file the open calculation was read from or last saved as.
    file: Option<String>,
    /// The name Save writes it under.
    name: String,
    c: Calc,
    saved: Option<Calc>,
    /// The typed text of every input, kept as typed.
    texts: BTreeMap<Input, String>,
    points_text: String,
    points_err: Option<String>,
    xs: XsForm,
    /// The last computation, for the calc and input problem it ran on.
    out: Option<(Calc, Option<String>, Result<Output, String>)>,
    ask_delete: bool,
    pending: Option<Pending>,
    status: Option<(String, bool)>,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    allow_close: bool,
}

const NEW_NAME: &str = "New calculation";

fn points_text(points: &[[f64; 2]]) -> String {
    points.iter().map(|p| format!("{}, {}", civil_engine::hydraulics::calc::trim_num(p[0]), civil_engine::hydraulics::calc::trim_num(p[1]))).collect::<Vec<_>>().join("\n")
}

/// Station, elevation lines (comma, semicolon, tab or spaces between);
/// blank lines and `#` comments are skipped.
pub fn parse_points(text: &str) -> Result<Vec<[f64; 2]>, String> {
    let mut out = Vec::new();
    for (k, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
        let nums: Vec<f64> = parts.iter().filter_map(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite()).collect();
        if parts.len() != 2 || nums.len() != 2 {
            // `0,5; 1,25` (a decimal-comma locale) reads as four numbers.
            if parts.len() == 4 && line.contains(',') && (line.contains(';') || line.contains(char::is_whitespace)) {
                return Err(format!("line {}: give station, elevation with a decimal point (a comma separates them)", k + 1));
            }
            return Err(format!("line {}: give station, elevation", k + 1));
        }
        if let Some(prev) = out.last().map(|p: &[f64; 2]| p[0]) {
            if nums[0] < prev {
                return Err(format!("line {}: stations must not go back (left to right)", k + 1));
            }
        }
        out.push([nums[0], nums[1]]);
    }
    Ok(out)
}

fn parse_num(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

impl HydroApp {
    pub fn new(cc: &eframe::CreationContext<'_>, folder: Option<PathBuf>, open: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        theme::apply(&cc.egui_ctx);
        Self::open_folder(folder, open, shot)
    }

    /// The window on project `folder` (or none), with no egui context
    /// (tests). `open` opens that saved calculation, or starts a new one
    /// of that name.
    pub fn open_folder(folder: Option<PathBuf>, open: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        let project = folder.as_ref().map(|f| Project::new(f.file_name().and_then(|n| n.to_str()).unwrap_or("project"), f));
        let mut app = Self {
            names: folder.as_deref().map(out::calc_names).unwrap_or_default(),
            dir: folder,
            project,
            lists: None,
            file: None,
            name: NEW_NAME.to_owned(),
            c: Calc::default(),
            saved: None,
            texts: BTreeMap::new(),
            points_text: String::new(),
            points_err: None,
            xs: XsForm::default(),
            out: None,
            ask_delete: false,
            pending: None,
            status: None,
            screenshot: shot,
            drive: None,
            close_now: false,
            allow_close: false,
        };
        app.set_calc(Calc::default());
        match open.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => match app.dir.as_deref().map(|d| out::load_calc(d, n)) {
                Some(Ok(_)) => app.load(n),
                _ => app.name = n.to_owned(),
            },
            None => {
                if app.dir.is_some() {
                    app.name = out::free_calc_name(app.dir.as_deref().unwrap(), NEW_NAME);
                }
            }
        }
        app
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    fn dirty(&self) -> bool {
        self.saved.as_ref() != Some(&self.c) || self.file.as_deref() != Some(self.name.as_str())
    }

    /// Show `c`: every field's text from it.
    fn set_calc(&mut self, c: Calc) {
        self.texts = Input::ALL.iter().map(|i| (*i, i.text(&c))).collect();
        self.points_text = points_text(&c.points);
        self.points_err = None;
        if let Some(x) = &c.xs {
            self.xs = XsForm { alignment: Some(x.alignment.clone()), group: Some(x.group.clone()), station: civil_engine::hydraulics::calc::trim_num(x.station), surface: Some(x.surface.clone()) };
        }
        self.c = c;
        self.out = None;
    }

    fn load(&mut self, name: &str) {
        let Some(dir) = self.dir.clone() else { return };
        match out::load_calc(&dir, name) {
            Ok((real, c)) => {
                self.saved = Some(c.clone());
                self.set_calc(c);
                self.name = real.clone();
                self.file = Some(real);
                self.ask_delete = false;
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn new_calc(&mut self) {
        let kind = self.c.kind;
        self.set_calc(Calc { kind, ..Calc::default() });
        self.name = self.dir.as_deref().map_or_else(|| NEW_NAME.to_owned(), |d| out::free_calc_name(d, NEW_NAME));
        self.file = None;
        self.saved = None;
        self.ask_delete = false;
    }

    fn want(&mut self, what: Pending) {
        if self.dirty() && self.dir.is_some() {
            self.pending = Some(what);
            return;
        }
        self.go(what);
    }

    fn go(&mut self, what: Pending) {
        self.pending = None;
        match what {
            Pending::Open(n) => self.load(&n),
            Pending::New => self.new_calc(),
            Pending::Close => {
                self.allow_close = true;
                self.close_now = true;
            }
        }
    }

    /// Save under the name field; a new name saves a copy.
    fn save(&mut self) -> Result<PathBuf, String> {
        let dir = self.dir.clone().ok_or("no project: open the window with --project to save")?;
        if let Some(e) = self.input_problem() {
            return Err(e);
        }
        let name = out::check_calc_name(&self.name)?;
        if self.file.as_deref().is_none_or(|f| !f.eq_ignore_ascii_case(&name)) && self.names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            return Err(format!("A calculation named '{name}' already exists"));
        }
        let path = out::save_calc(&dir, &name, &self.c)?;
        self.name = name.clone();
        self.file = Some(name);
        self.saved = Some(self.c.clone());
        self.names = out::calc_names(&dir);
        Ok(path)
    }

    fn do_save(&mut self) {
        self.status = Some(match self.save() {
            Ok(p) => (format!("Saved {}", p.display()), false),
            Err(e) => (format!("Not saved: {e}"), true),
        });
    }

    fn delete(&mut self) {
        self.ask_delete = false;
        let (Some(dir), Some(file)) = (self.dir.clone(), self.file.clone()) else {
            self.new_calc();
            return;
        };
        match out::delete_calc(&dir, &file) {
            Ok(p) => {
                self.names = out::calc_names(&dir);
                self.status = Some((format!("Moved to {}", p.display()), false));
                self.new_calc();
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    /// The first typed field that does not read, with why.
    fn input_problem(&self) -> Option<String> {
        for i in self.c.inputs() {
            let t = self.texts.get(&i).map(String::as_str).unwrap_or("");
            if let Some(e) = Self::field_error(i, t) {
                return Some(format!("{}: {e}", self.c.input_label(i)));
            }
        }
        if self.c.shape == ShapeKind::Irregular {
            if let Some(e) = &self.points_err {
                return Some(format!("Points: {e}"));
            }
        }
        None
    }

    fn field_error(i: Input, text: &str) -> Option<String> {
        if text.trim().is_empty() {
            return (!i.optional()).then(|| "give a value".to_owned());
        }
        match parse_num(text) {
            None => Some("not a number".into()),
            Some(v) => i.check(v),
        }
    }

    /// Type `text` into input `i` (what the field does on every change).
    fn type_input(&mut self, i: Input, text: &str) {
        self.texts.insert(i, text.to_owned());
        if Self::field_error(i, text).is_none() {
            self.c.set(i, parse_num(text));
        }
    }

    fn type_points(&mut self, text: &str) {
        self.points_text = text.to_owned();
        match parse_points(text) {
            Ok(p) => {
                self.points_err = None;
                if p != self.c.points {
                    self.c.points = p;
                    self.c.xs = None;
                }
            }
            Err(e) => self.points_err = Some(e),
        }
    }

    fn set_kind(&mut self, k: CalcKind) {
        self.c.kind = k;
        let ok = self.c.kind_shapes();
        if !ok.is_empty() && !ok.contains(&self.c.shape) {
            self.c.shape = if ok.contains(&ShapeKind::Trapezoidal) { ShapeKind::Trapezoidal } else { ok[0] };
        }
    }

    fn set_design(&mut self, m: DesignMode) {
        self.c.design = m;
        let ok = Calc::design_shapes(m);
        if !ok.contains(&self.c.shape) {
            self.c.shape = if ok.contains(&ShapeKind::Trapezoidal) { ShapeKind::Trapezoidal } else { ok[0] };
        }
    }

    /// Recompute when the calc changed since the last run.
    fn ensure_out(&mut self) {
        let problem = self.input_problem();
        if self.out.as_ref().is_some_and(|(c, p, _)| *c == self.c && *p == problem) {
            return;
        }
        let r = match &problem {
            Some(e) => Err(e.clone()),
            None => compute(&self.c),
        };
        self.out = Some((self.c.clone(), problem, r));
    }

    fn result(&mut self) -> &Result<Output, String> {
        self.ensure_out();
        &self.out.as_ref().expect("computed").2
    }

    fn sample(&mut self) {
        let Some(p) = &self.project else { return };
        let (Some(a), Some(g), Some(s)) = (self.xs.alignment.clone(), self.xs.group.clone(), self.xs.surface.clone()) else {
            self.status = Some(("Pick the alignment, sample line group and surface first".into(), true));
            return;
        };
        let Some(st) = parse_num(&self.xs.station) else {
            self.status = Some(("Cross section station: not a number".into(), true));
            return;
        };
        let src = XsSource { alignment: a, group: g, station: st, surface: s };
        match out::sample_cross_section(p, &src) {
            Ok((pts, real)) => {
                self.c.points = pts;
                self.c.xs = Some(XsSource { station: real, ..src });
                self.c.bank_left = None;
                self.c.bank_right = None;
                for i in [Input::BankLeft, Input::BankRight] {
                    self.texts.insert(i, String::new());
                }
                self.points_text = points_text(&self.c.points);
                self.points_err = None;
                self.xs.station = civil_engine::hydraulics::calc::trim_num(real);
                self.status = Some((format!("Sampled {} at {}", civil_engine::format::plural(self.c.points.len(), "point"), out::station_text(real)), false));
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn export(&mut self, csv: bool) -> Result<PathBuf, String> {
        let dir = self.dir.clone().ok_or("no project: open the window with --project to export")?;
        let name = out::check_calc_name(&self.name)?;
        let pname = self.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let c = self.c.clone();
        let o = self.result().clone()?;
        let rdir = dir.join("reports");
        std::fs::create_dir_all(&rdir).map_err(|e| format!("Cannot create {}: {e}", rdir.display()))?;
        let stem = civil_engine::names::file_stem(&format!("{name}_Hydraulics"));
        let path = rdir.join(format!("{stem}.{}", if csv { "csv" } else { "html" }));
        let text = if csv { out::to_csv(&pname, &name, &c, &o) } else { out::to_html(&pname, &name, &c, &o) };
        civil_engine::project::write_atomic(&path, text)?;
        Ok(path)
    }

    fn do_export(&mut self, csv: bool) {
        self.status = Some(match self.export(csv) {
            Ok(p) => (format!("Wrote {}", p.display()), false),
            Err(e) => (format!("Not exported: {e}"), true),
        });
    }

    fn copy_text(&mut self) -> String {
        let name = self.name.clone();
        let c = self.c.clone();
        let r = self.result().clone();
        out::results_text(&name, &c, &r)
    }

    /// One line of what the window shows; a driven run prints it at the end.
    fn state_line(&mut self) -> String {
        let kind = self.c.kind.label();
        let shape = self.c.shape.label();
        let name = self.name.clone();
        let dirty = self.dirty();
        let r = match self.result() {
            Ok(o) => format!("rows {}", o.rows.len()),
            Err(e) => format!("problem: {e}"),
        };
        format!("hydraulics-window: {name} | {kind} | {shape} | {r}{}", if dirty { " | unsaved" } else { "" })
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    /// The whole window inside `ui` (the driven test draws this).
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        self.ensure_out();
        egui::Panel::top("hyd-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::left("hyd-picker")
            .resizable(true)
            .default_size(230.0)
            .size_range(190.0..=360.0)
            .frame(theme::side_frame())
            .show(ui, |ui| self.picker(ui));
        egui::Panel::right("hyd-results")
            .resizable(true)
            .default_size(560.0)
            .size_range(340.0..=1200.0)
            .frame(theme::content_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("hyd-results-scroll").auto_shrink([false, false]).show(ui, |ui| self.results(ui));
            });
        egui::CentralPanel::default()
            .frame(theme::content_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("hyd-inputs").auto_shrink([false, false]).show(ui, |ui| self.inputs(ui));
            });
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::HYDRAULICS);
            ui.separator();
            let where_ = self.dir.as_ref().map_or_else(|| "no project (Save and Export need --project)".to_owned(), |d| d.display().to_string());
            ui_kit::title_detail(ui, where_);
            ui.separator();
            let has = self.dir.is_some();
            if ui.button("Copy results").named("Copy results").clicked() {
                let t = self.copy_text();
                ui.ctx().copy_text(t);
                self.status = Some(("Results copied to the clipboard".into(), false));
            }
            if ui.add_enabled(has, ui_kit::save_button("Save", has)).named("Save").on_hover_text("Save the calculation (Ctrl+S)").clicked() {
                self.do_save();
            }
            if ui.add_enabled(has, egui::Button::new("Export CSV")).named("Export CSV").clicked() {
                self.do_export(true);
            }
            if ui.add_enabled(has, egui::Button::new("Export HTML")).named("Export HTML").clicked() {
                self.do_export(false);
            }
            if let Some((msg, err)) = &self.status {
                ui.separator();
                ui_kit::status(ui, msg.as_str(), ui_kit::Tone::of_error(*err));
            }
        });
        if let Some(p) = self.pending.clone() {
            ui.add_space(theme::space::XS);
            ui_kit::notice(ui, ui_kit::Tone::Warning, |ui| {
                ui.label(RichText::new(format!("'{}' has unsaved changes.", self.name)).color(theme::WARNING));
                let go = if p == Pending::Close { "Save and close" } else { "Save and go on" };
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

    fn picker(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Calculation"));
        ui.add_space(theme::space::XS);
        for k in CalcKind::ALL {
            let on = self.c.kind == k;
            if ui.add(egui::Button::selectable(on, k.label()).min_size(egui::vec2(ui.available_width(), 0.0))).on_hover_text(k.hint()).named(&format!("Calc: {}", k.label())).clicked() {
                self.set_kind(k);
            }
        }
        ui_kit::hint(ui, self.c.kind.hint());
        ui.add_space(theme::space::MD);
        ui.separator();
        ui.label(ui_kit::heading("Saved"));
        ui_kit::hint(ui, "hydraulics/calcs/ in the project");
        if self.dir.is_none() {
            ui_kit::hint(ui, "(no project)");
            return;
        }
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("hyd-names").max_height((ui.available_height() - 90.0).max(60.0)).show(ui, |ui| {
            for n in &self.names {
                let on = self.file.as_deref() == Some(n.as_str());
                if ui.add(egui::Button::selectable(on, n).truncate()).on_hover_text(n.as_str()).named(&format!("Open: {n}")).clicked() && !on {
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
        let cells = [
            ui_kit::Cell { label: "New", name: "New calculation".into(), hover: "A new calculation of the picked kind", enabled: true, selected: None },
            ui_kit::Cell { label: "Delete", name: "Delete calculation".into(), hover: "Move this calculation to hydraulics/calcs/deleted/", enabled: true, selected: None },
        ];
        match ui_kit::even_buttons(ui, 80.0, &cells) {
            Some(0) => self.want(Pending::New),
            Some(1) => self.ask_delete = true,
            _ => {}
        }
        if self.ask_delete {
            let what = if self.file.is_some() { format!("Delete '{}'?", self.name) } else { "Drop this unsaved calculation?".into() };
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

    fn inputs(&mut self, ui: &mut egui::Ui) {
        let badge = if self.dirty() { "unsaved" } else { "saved" };
        ui_kit::section(ui, "hyd-calc", self.c.kind.label(), badge, |ui| self.calc_section(ui));
        if self.c.kind != CalcKind::Weir {
            let title = if self.c.kind == CalcKind::Culvert { "Barrel" } else if self.c.kind == CalcKind::Transition { "Upstream section" } else { "Section" };
            ui_kit::section(ui, "hyd-section", title, self.c.shape_label(self.c.shape), |ui| self.section_section(ui));
        }
        ui_kit::section(ui, "hyd-flow", "Flow", "", |ui| {
            let inputs = self.c.flow_inputs();
            self.input_grid(ui, "hyd-flow-grid", &inputs);
        });
        ui.add_space(theme::space::LG);
    }

    fn calc_section(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("hyd-calc-grid").num_columns(2).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
            ui.label("Name");
            let r = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY));
            control::seen_value(r, "Calculation name", Kind::Field, || self.name.clone());
            ui.end_row();
            match self.c.kind {
                CalcKind::Design => {
                    ui.label("Design");
                    let mut pick = None;
                    let combo = egui::ComboBox::from_id_salt("hyd-design").selected_text(self.c.design.label()).width(240.0).show_ui(ui, |ui| {
                        for m in DesignMode::ALL {
                            if ui.selectable_label(self.c.design == m, m.label()).named(&format!("Design: {}", m.label())).clicked() {
                                pick = Some(m);
                            }
                        }
                    });
                    control::seen_value(combo.response, "Design", Kind::Button, || self.c.design.label().to_owned());
                    if let Some(m) = pick {
                        self.set_design(m);
                    }
                    ui.end_row();
                }
                CalcKind::Transition => {
                    ui.label("Type");
                    if let Some(t) = Self::combo(ui, "hyd-trans", "Type", self.c.transition, &TransitionType::ALL, |t| t.label()) {
                        self.c.transition = t;
                    }
                    ui.end_row();
                }
                CalcKind::Culvert => {
                    ui.label("Inlet");
                    if let Some(t) = Self::combo(ui, "hyd-inlet", "Inlet", self.c.inlet, &InletType::ALL, |t| t.label()) {
                        self.c.inlet = t;
                    }
                    ui.end_row();
                }
                CalcKind::Weir => {
                    ui.label("Weir");
                    if let Some(t) = Self::combo(ui, "hyd-weir", "Weir", self.c.weir_kind, &WeirKind::ALL, |t| t.label()) {
                        self.c.weir_kind = t;
                    }
                    ui.end_row();
                    ui.label("Compute");
                    if let Some(t) = Self::combo(ui, "hyd-weir-mode", "Compute", self.c.weir_mode, &WeirMode::ALL, |t| t.label()) {
                        self.c.weir_mode = t;
                    }
                    ui.end_row();
                }
                CalcKind::Gvf => {
                    ui.label("Method");
                    let mut pick = None;
                    let combo = egui::ComboBox::from_id_salt("hyd-method").selected_text(self.c.method.label()).width(240.0).show_ui(ui, |ui| {
                        for m in GvfMethod::ALL {
                            if ui.selectable_label(self.c.method == m, m.label()).named(&format!("Method: {}", m.label())).clicked() {
                                pick = Some(m);
                            }
                        }
                    });
                    control::seen_value(combo.response, "Method", Kind::Button, || self.c.method.label().to_owned());
                    if let Some(m) = pick {
                        self.c.method = m;
                    }
                    ui.end_row();
                }
                _ => {}
            }
            ui.label("Notes");
            let r = ui.add(egui::TextEdit::singleline(&mut self.c.notes).desired_width(f32::INFINITY));
            control::seen_value(r, "Notes", Kind::Field, || self.c.notes.clone());
            ui.end_row();
        });
        if self.c.kind == CalcKind::Gvf {
            ui_kit::hint(ui, "Stations grow downstream; station 0 is the control. A subcritical control is computed upstream, a supercritical one downstream.");
        }
    }

    /// A combo box over `all`; the value picked, if any.
    fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, name: &str, cur: T, all: &[T], label: impl Fn(T) -> &'static str) -> Option<T> {
        let mut pick = None;
        let combo = egui::ComboBox::from_id_salt(id).selected_text(label(cur)).width(260.0).show_ui(ui, |ui| {
            for &m in all {
                if ui.selectable_label(cur == m, label(m)).named(&format!("{name}: {}", label(m))).clicked() {
                    pick = Some(m);
                }
            }
        });
        control::seen_value(combo.response, name, Kind::Button, || label(cur).to_owned());
        pick
    }

    fn section_section(&mut self, ui: &mut egui::Ui) {
        let shapes = self.c.kind_shapes();
        ui.horizontal_wrapped(|ui| {
            for s in shapes {
                let label = self.c.shape_label(s);
                if ui.add(egui::Button::selectable(self.c.shape == s, label)).named(&format!("Shape: {label}")).clicked() {
                    self.c.shape = s;
                }
            }
        });
        let inputs = self.c.shape_inputs();
        if inputs.is_empty() {
            ui_kit::hint(ui, "The design finds the section's size.");
        } else {
            self.input_grid(ui, "hyd-shape-grid", &inputs);
        }
        if self.c.shape == ShapeKind::Irregular {
            self.irregular(ui);
        }
    }

    fn input_grid(&mut self, ui: &mut egui::Ui, id: &str, inputs: &[Input]) {
        egui::Grid::new(id).num_columns(3).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
            for &i in inputs {
                let label = self.c.input_label(i);
                ui.label(label);
                let mut text = self.texts.get(&i).cloned().unwrap_or_default();
                let hint = i.blank_hint();
                let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(hint).desired_width(110.0));
                let r = control::seen_value(r, label, Kind::Field, || text.clone());
                if r.changed() {
                    self.type_input(i, &text);
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i.unit()).color(theme::TEXT_DIM));
                    if let Some(e) = Self::field_error(i, &text) {
                        ui.label(RichText::new(e).color(theme::DANGER));
                    }
                });
                ui.end_row();
            }
        });
    }

    fn irregular(&mut self, ui: &mut egui::Ui) {
        ui_kit::sub_heading(ui, "Points (station, elevation), left to right");
        let mut text = self.points_text.clone();
        let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(6).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
        let r = control::seen_value(r, "Points", Kind::Field, || text.clone());
        if r.changed() {
            self.type_points(&text);
        }
        if let Some(e) = &self.points_err {
            ui.label(RichText::new(e).color(theme::DANGER));
        }
        ui_kit::sub_heading(ui, "From a project cross section");
        let Some(p) = &self.project else {
            ui_kit::hint(ui, "Open the window with --project to sample a project's cross sections.");
            return;
        };
        if self.lists.is_none() {
            self.lists = Some(Lists::of(p));
        }
        let lists = self.lists.clone().unwrap_or_default();
        egui::Grid::new("hyd-xs-grid").num_columns(2).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
            let groups: Vec<String> = lists.groups.iter().filter(|g| self.xs.alignment.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&g.0))).map(|g| g.1.clone()).collect();
            Self::name_combo(ui, "hyd-xs-align", "Alignment", &lists.aligns, &mut self.xs.alignment);
            Self::name_combo(ui, "hyd-xs-group", "Sample line group", &groups, &mut self.xs.group);
            ui.label("Station");
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.xs.station).desired_width(110.0));
                control::seen_value(r, "Cross section station", Kind::Field, || self.xs.station.clone());
                let stations = lists
                    .groups
                    .iter()
                    .find(|g| self.xs.alignment.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&g.0)) && self.xs.group.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&g.1)))
                    .map(|g| g.2.clone())
                    .unwrap_or_default();
                if !stations.is_empty() {
                    ui.label(RichText::new(format!("{}, {} to {}", civil_engine::format::plural(stations.len(), "line"), out::station_text(stations[0]), out::station_text(stations[stations.len() - 1]))).color(theme::TEXT_DIM));
                }
            });
            ui.end_row();
            Self::name_combo(ui, "hyd-xs-surface", "Surface", &lists.surfaces, &mut self.xs.surface);
        });
        if ui.button("Sample the cross section").named("Sample cross section").clicked() {
            self.sample();
        }
        ui_kit::hint(ui, "The nearest sample line of the group is cut on the surface; banks reset to the ends.");
    }

    fn name_combo(ui: &mut egui::Ui, id: &str, label: &str, options: &[String], value: &mut Option<String>) {
        let shown = value.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| "(pick)".to_owned());
        ui.label(label);
        let mut pick = None;
        let combo = egui::ComboBox::from_id_salt(id).selected_text(shown.clone()).width(220.0).show_ui(ui, |ui| {
            for o in options {
                let on = value.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(o));
                if ui.selectable_label(on, o).named(&format!("{label}: {o}")).clicked() {
                    pick = Some(o.clone());
                }
            }
        });
        control::seen_value(combo.response, label, Kind::Button, || shown);
        if let Some(p) = pick {
            *value = Some(p);
        }
        ui.end_row();
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        let r = self.result().clone();
        let o = match r {
            Ok(o) => o,
            Err(e) => {
                ui_kit::section(ui, "hyd-res", "Results", "no result", |ui| {
                    ui.label(RichText::new(e).color(theme::DANGER));
                });
                return;
            }
        };
        let n = o.rows.len().to_string();
        ui_kit::section(ui, "hyd-res", "Results", &n, |ui| {
            egui::Grid::new("hyd-res-grid").num_columns(4).striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for row in &o.rows {
                    ui.label(&row.label);
                    ui.label(RichText::new(&row.symbol).color(theme::TEXT_DIM));
                    let v = ui.label(RichText::new(row.text()).monospace().color(if matches!(row.value, Val::Text(_)) { theme::PRIMARY } else { theme::TEXT }));
                    control::seen_value(v, &format!("Result: {}", row.symbol), Kind::Field, || row.text());
                    ui.label(RichText::new(&row.unit).color(theme::TEXT_DIM));
                    ui.end_row();
                }
            });
            for note in &o.notes {
                ui.label(RichText::new(note).color(theme::WARNING));
            }
        });
        if let Some(d) = &o.drawing {
            ui_kit::section(ui, "hyd-draw", "Section drawing", "", |ui| draw_section(ui, d));
        }
        if let Some(ch) = &o.chart {
            ui_kit::section(ui, "hyd-chart", "Chart", &ch.title, |ui| draw_chart(ui, ch));
        }
        if let Some(t) = &o.table {
            let n = t.rows.len().to_string();
            ui_kit::section(ui, "hyd-table", "Profile", &n, |ui| {
                egui::ScrollArea::both().id_salt("hyd-table-scroll").max_height(320.0).show(ui, |ui| {
                    egui::Grid::new("hyd-table-grid").striped(true).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
                        for (h, u, _) in &t.columns {
                            ui.label(RichText::new(if u.is_empty() { h.clone() } else { format!("{h} ({u})") }).strong());
                        }
                        ui.end_row();
                        for row in &t.rows {
                            for (v, c) in row.iter().zip(&t.columns) {
                                ui.label(RichText::new(civil_engine::report::fixed(*v, c.2)).monospace());
                            }
                            ui.end_row();
                        }
                    });
                });
            });
        }
    }
}

/// Series colours on the dark canvas.
const COLORS: [egui::Color32; 6] = [
    theme::PRIMARY,
    theme::DANGER,
    theme::PROFILE_DESIGN,
    theme::WARNING,
    theme::PROFILE_CURVE,
    theme::TEXT_DIM,
];

/// Data → screen: `b` = (x0, x1, y0, y1) into `r`, y up.
struct Map {
    b: [f64; 4],
    r: egui::Rect,
}

impl Map {
    fn new(mut b: [f64; 4], r: egui::Rect, equal: bool) -> Self {
        if b[1] - b[0] < 1e-9 {
            b = [b[0] - 0.5, b[1] + 0.5, b[2], b[3]];
        }
        if b[3] - b[2] < 1e-9 {
            b = [b[0], b[1], b[2] - 0.5, b[3] + 0.5];
        }
        let (px, py) = ((b[1] - b[0]) * 0.05, (b[3] - b[2]) * 0.06);
        let mut b = [b[0] - px, b[1] + px, b[2] - py, b[3] + py];
        if equal {
            let s = ((b[1] - b[0]) / r.width() as f64).max((b[3] - b[2]) / r.height() as f64);
            let (cx, cy) = ((b[0] + b[1]) / 2.0, (b[2] + b[3]) / 2.0);
            let (hw, hh) = (s * r.width() as f64 / 2.0, s * r.height() as f64 / 2.0);
            b = [cx - hw, cx + hw, cy - hh, cy + hh];
        }
        Map { b, r }
    }
    fn p(&self, x: f64, y: f64) -> Pos2 {
        Pos2::new(
            self.r.left() + ((x - self.b[0]) / (self.b[1] - self.b[0])) as f32 * self.r.width(),
            self.r.bottom() - ((y - self.b[2]) / (self.b[3] - self.b[2])) as f32 * self.r.height(),
        )
    }
}

/// The wet strips of a section under depth `y`: (z low, z high, x left,
/// x right) by scanlines, so any outline (a pipe over half full, pools
/// under a ridge) shades only its water.
pub fn wet_strips(outline: &[[f64; 2]], y: f64, n: usize) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    for k in 0..n {
        let (z0, z1) = (y * k as f64 / n as f64, y * (k + 1) as f64 / n as f64);
        let z = (z0 + z1) / 2.0;
        let mut xs: Vec<f64> = outline
            .windows(2)
            .filter(|w| (w[0][1] - z) * (w[1][1] - z) < 0.0)
            .map(|w| w[0][0] + (z - w[0][1]) / (w[1][1] - w[0][1]) * (w[1][0] - w[0][0]))
            .collect();
        xs.sort_by(f64::total_cmp);
        for pair in xs.chunks(2) {
            if let [a, b] = pair {
                out.push([z0, z1, *a, *b]);
            }
        }
    }
    out
}

fn draw_section(ui: &mut egui::Ui, d: &Drawing) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 230.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::PANEL);
    let mut b = [f64::INFINITY, f64::NEG_INFINITY, 0.0_f64, f64::NEG_INFINITY];
    for p in &d.outline {
        b = [b[0].min(p[0]), b[1].max(p[0]), b[2].min(p[1]), b[3].max(p[1])];
    }
    if !b[0].is_finite() {
        return;
    }
    let m = Map::new(b, rect.shrink2(egui::vec2(70.0, 14.0)), true);
    let water = theme::WATER_FILL;
    if let Some(y) = d.water {
        for s in wet_strips(&d.outline, y, 80) {
            let r = egui::Rect::from_two_pos(m.p(s[2], s[0]), m.p(s[3], s[1]));
            painter.rect_filled(r, 0.0, water);
        }
        for [a, bx] in d.water_lines(y) {
            painter.line_segment([m.p(a, y), m.p(bx, y)], egui::Stroke::new(1.5, theme::PRIMARY));
        }
    }
    let pts: Vec<Pos2> = d.outline.iter().map(|p| m.p(p[0], p[1])).collect();
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, theme::TEXT)));
    let font = egui::FontId::proportional(theme::font::TINY);
    for (k, (name, y)) in d.marks.iter().enumerate() {
        let c = COLORS[(k + 1) % COLORS.len()];
        let (a, bb) = (m.p(b[0], *y), m.p(b[1], *y));
        painter.extend(egui::Shape::dashed_line(&[a, bb], egui::Stroke::new(1.0, c), 6.0, 4.0));
        painter.text(Pos2::new(rect.left() + 66.0, a.y), egui::Align2::RIGHT_CENTER, format!("{name} {}", civil_engine::report::fixed(*y, 3)), font.clone(), c);
    }
}

fn draw_chart(ui: &mut egui::Ui, ch: &Chart) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 260.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::PANEL);
    let Some(b) = ch.bounds() else { return };
    let plot = egui::Rect::from_min_max(rect.min + egui::vec2(56.0, 10.0), rect.max - egui::vec2(130.0, 30.0));
    let m = Map::new(b, plot, false);
    painter.rect_stroke(plot, 0.0, egui::Stroke::new(1.0, theme::DIVIDER), egui::StrokeKind::Inside);
    let font = egui::FontId::proportional(theme::font::TINY);
    let f = civil_engine::report::fixed;
    painter.text(plot.left_bottom() + egui::vec2(0.0, 4.0), egui::Align2::LEFT_TOP, f(m.b[0], 2), font.clone(), theme::TEXT_DIM);
    painter.text(plot.right_bottom() + egui::vec2(0.0, 4.0), egui::Align2::RIGHT_TOP, f(m.b[1], 2), font.clone(), theme::TEXT_DIM);
    painter.text(plot.center_bottom() + egui::vec2(0.0, 14.0), egui::Align2::CENTER_TOP, &ch.x_label, font.clone(), theme::TEXT_DIM);
    painter.text(plot.left_bottom() - egui::vec2(4.0, 0.0), egui::Align2::RIGHT_BOTTOM, f(m.b[2], 2), font.clone(), theme::TEXT_DIM);
    painter.text(plot.left_top() - egui::vec2(4.0, 0.0), egui::Align2::RIGHT_TOP, f(m.b[3], 2), font.clone(), theme::TEXT_DIM);
    painter.text(Pos2::new(rect.left() + 4.0, plot.center().y), egui::Align2::LEFT_CENTER, &ch.y_label, font.clone(), theme::TEXT_DIM);
    let clip = ui.painter_at(plot.expand(4.0));
    for (k, s) in ch.series.iter().enumerate() {
        let c = COLORS[k % COLORS.len()];
        let pts: Vec<Pos2> = s.points.iter().map(|p| m.p(p[0], p[1])).collect();
        match s.style {
            Style::Line => {
                clip.add(egui::Shape::line(pts, egui::Stroke::new(2.0, c)));
            }
            Style::Dashed => clip.extend(egui::Shape::dashed_line(&pts, egui::Stroke::new(1.0, c), 6.0, 4.0)),
            Style::Points => {
                for p in pts {
                    clip.circle_filled(p, 4.0, c);
                }
            }
        }
        let ly = plot.top() + 8.0 + 16.0 * k as f32;
        painter.line_segment([Pos2::new(plot.right() + 10.0, ly), Pos2::new(plot.right() + 28.0, ly)], egui::Stroke::new(3.0, c));
        painter.text(Pos2::new(plot.right() + 32.0, ly), egui::Align2::LEFT_CENTER, &s.name, font.clone(), theme::TEXT);
    }
}

impl eframe::App for HydroApp {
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
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) && self.dir.is_some() {
            self.do_save();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() && self.dir.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        self.draw(ui);
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The window title.
pub fn title(folder: Option<&Path>) -> String {
    match folder {
        Some(f) => format!("{} — {}", crate::ui_kit::window_name::HYDRAULICS, f.file_name().and_then(|n| n.to_str()).unwrap_or("project")),
        None => crate::ui_kit::window_name::HYDRAULICS.to_owned(),
    }
}

#[cfg(test)]
#[path = "hydraulics_window_tests.rs"]
mod tests;
