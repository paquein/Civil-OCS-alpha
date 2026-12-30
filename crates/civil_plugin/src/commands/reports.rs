//! Report commands (alignment, profile, section and surface statistics).

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_ALIGNREPORT [name | *] [STEP=<m>]`: CSV reports in
/// `<project>/reports/`, after Civil 3D's alignment reports:
/// `<name>_PI.csv` (PI stations), `<name>_Elements.csv` (lines, curves,
/// spirals) and `<name>_Stations.csv` (every STEP metres, 20 by default,
/// plus geometry points). Bare, with a project open, [`AlignReportDialog`]
/// asks for the alignment (or all) and STEP; with no alignments it says so.
pub fn align_report(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match AlignReportDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let (name, step) = align_report_args(args)?;
        let p = project::current(host)?;
        let list = if name == "*" { p.alignments() } else { vec![super::alignment_edit::named_alignment(&p, &alignment_arg(host, &name)?)?] };
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        for d in &list {
            let n = d.name.clone().unwrap_or_default();
            let a = Alignment::new(d).map_err(|e| format!("{n}: {e}"))?;
            let stem = project::file_stem(&n);
            let write = |suffix: &str, text: &str| {
                let path = dir.join(format!("{stem}_{suffix}.csv"));
                civil_engine::history::write(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
                // The printable page beside it (the CSV is unchanged).
                crate::rptout::html_beside(&path, text, &format!("Alignment {suffix} Report — {n}"), &p.name).map(|_| ())
            };
            match report::pi_report(&a) {
                Some(t) => write("PI", &t)?,
                None => {
                    // An earlier report would otherwise stay, describing a
                    // shape the alignment no longer has.
                    let _ = civil_engine::history::remove_file(dir.join(format!("{stem}_PI.csv")));
                    let _ = civil_engine::history::remove_file(dir.join(format!("{stem}_PI.html")));
                    host.push_output(&format!("  {n}: no PI report (it has no PI form)"));
                }
            }
            let e_max = p.load_super(&n).map_or(6.0, |s| s.e_max);
            let checks = civil_engine::alignment::design::check(&a, e_max);
            write("Elements", &(report::element_report(&a) + &report::design_check_block(&a, &checks, e_max)))?;
            write("Stations", &report::station_report(&a, step)?)?;
            write("StationCurve", &report::station_curve_report(&a))?;
            host.push_output(&format!("  {n}"));
        }
        host.push_info(&format!("Civil-OCS: wrote reports for {} to {}", plural(list.len(), "alignment"), dir.display()));
        Ok(())
    });
}

/// `args` as `RD_ALIGNREPORT` reads them: the alignment's name (`*` for
/// all, `#<handle>` for a picked one, empty for none) and STEP (20 when
/// not given). Shared with [`AlignReportDialog`], so its line reads as the
/// typed form does.
fn align_report_args(args: &str) -> Result<(String, f64), String> {
    let mut step = 20.0;
    let mut name = Vec::new();
    for tok in args.split_whitespace() {
        match tok.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("STEP") => {
                step = v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{tok}: needs a positive number"))?
            }
            _ => name.push(tok),
        }
    }
    Ok((name.join(" "), step))
}

/// The bare `RD_ALIGNREPORT` dialog: the alignment, or all alignments, and
/// STEP. OK checks the values as the typed form would and dispatches it; a
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct AlignReportDialog {
    /// The project's named alignments.
    aligns: Vec<String>,
    /// 0 is all alignments (`*`), then `aligns[choice - 1]`.
    choice: usize,
    step: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl AlignReportDialog {
    fn new(aligns: Vec<String>) -> Self {
        Self { aligns, choice: 0, step: "20".into(), error: None, closed: false }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        (!aligns.is_empty()).then(|| Self::new(aligns))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Alignment Reports").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = std::iter::once("All alignments (*)".to_owned()).chain(self.aligns.iter().cloned()).collect();
        d.with_control(DialogControl::InfoText {
            text: "Writes the alignment's PI, element, station and station-and-curve reports as CSV files to reports/ in the project.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options, default_index: self.choice })
        .with_control(DialogControl::Text { id: "step".into(), label: "Station interval (m):".into(), default: self.step.clone() })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("STEP", "Station interval")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index <= self.aligns.len() {
                self.choice = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("step") {
            self.step = t.trim().to_owned();
        }
        // One number, so the typed line's STEP= token is all of it.
        if self.step.split_whitespace().count() > 1 {
            return Err(format!("STEP='{}': one positive number", self.step));
        }
        let name = match self.choice {
            0 => "*",
            i => {
                let n = self.aligns[i - 1].as_str();
                // The line reads the name as words; = and # read as options and handles.
                let words = n.split_whitespace().collect::<Vec<_>>().join(" ");
                if words != n || n.contains(['=', '#']) {
                    return Err(format!("'{n}': the typed line can't carry this alignment's name (spaces between words, no = or #)"));
                }
                if n == "*" {
                    return Err("'*': the typed line reads this alignment's name as all alignments".into());
                }
                n
            }
        };
        let line = format!("RD_ALIGNREPORT {name} STEP={}", self.step);
        // The typed form's own checks, on the line OK would dispatch.
        let (read, _) = align_report_args(line.strip_prefix("RD_ALIGNREPORT ").unwrap())?;
        if read != name {
            return Err(format!("the typed line would read the alignment as '{read}'"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for AlignReportDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNREPORT  {e}. Fix the values:"),
            None => "RD_ALIGNREPORT  Alignment reports:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_SURFSTATS <surface | *>`: Civil 3D's surface statistics (points,
/// triangles, elevations, 2D and 3D area, slopes, extents), printed and
/// written to `reports/<surface>_Statistics.csv`.
pub fn surf_stats(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let args = args.trim();
        // Bare with a surface selected in the drawing: that surface (batch
        // 5, the Surface tab's Statistics); `*` is still every surface.
        let selected = if args.is_empty() { super::dialog_rules::selection().surface.and_then(|s| p.surface(&s).ok()) } else { None };
        let list = match selected {
            Some(s) => {
                host.push_info(&format!("Using the selected surface '{}'.", s.name));
                vec![s]
            }
            None if args.is_empty() || args == "*" => p.surfaces(),
            None => vec![p.surface(args)?],
        };
        if list.is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let mut written = 0;
        for s in &list {
            let path = dir.join(format!("{}_Statistics.csv", project::file_stem(&s.name)));
            let Some(st) = s.tin.statistics() else {
                // A file from when it had triangles would describe a surface it no longer is.
                let _ = civil_engine::history::remove_file(&path);
                let _ = civil_engine::history::remove_file(path.with_extension("html"));
                host.push_output(&format!("  {}: no triangles", s.name));
                continue;
            };
            let rows = surface_stat_rows(&st);
            host.push_output(&format!("  {}:", s.name));
            for (k, v) in &rows {
                host.push_output(&format!("    {k}: {v}"));
            }
            let mut csv = String::from("Statistic,Value\n");
            for (k, v) in &rows {
                csv += &format!("{k},{v}\n");
            }
            civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            crate::rptout::html_beside(&path, &csv, &format!("Surface Statistics — {}", s.name), &p.name)?;
            written += 1;
        }
        host.push_info(&format!("Civil-OCS: statistics of {} in {}.", plural(written, "surface"), dir.display()));
        Ok(())
    });
}

pub(super) fn surface_stat_rows(st: &civil_engine::surface::SurfaceStats) -> Vec<(&'static str, String)> {
    let f = crate::report::f3;
    vec![
        ("Points", st.vertices.to_string()),
        ("Triangles", st.triangles.to_string()),
        ("MinElevation", f(st.min_z)),
        ("MaxElevation", f(st.max_z)),
        ("MeanElevation", f(st.mean_z)),
        ("MeanPointElevation", f(st.mean_vertex_z)),
        ("Area2D", f(st.area_2d)),
        ("Area3D", f(st.area_3d)),
        ("MinSlope%", f(st.min_slope)),
        ("MaxSlope%", f(st.max_slope)),
        ("MeanSlope%", f(st.mean_slope)),
        ("MinNorthing", f(st.extents[0])),
        ("MinEasting", f(st.extents[1])),
        ("MaxNorthing", f(st.extents[2])),
        ("MaxEasting", f(st.extents[3])),
    ]
}

/// `RD_PROFREPORT <profile> [ALIGN=<alignment>] [STEP=<m>] [EG=<profile>]`:
/// the PVI table with grades and vertical curve figures (length, K, BVC,
/// EVC, high/low point), on the command line and in
/// `reports/<alignment>_<profile>_PVI.csv`, plus the Stations and
/// VerticalCurves CSVs. Bare, with a project open, [`ProfReportDialog`]
/// asks for the profile, STEP and EG; with no profiles it says so.
pub fn prof_report(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match ProfReportDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no profiles. Make one with RD_PROFILESURF or RD_PVI.", p.name)),
            };
        }
        let parsed = prof_report_args(args)?;
        let p = project::current(host)?;
        // Everything that can refuse, the EG= lookup too, is done in
        // `prof_report_texts`, before anything is printed or written: a
        // refused report leaves no files behind.
        let pr = find_profile(&p, &parsed.name, parsed.align.as_deref())?;
        let a = load(host, &pr.alignment)?;
        let texts = prof_report_texts(&p, &a, &pr, &parsed)?;
        for line in &texts.output {
            host.push_output(line);
        }
        let path = p.dir.join("reports").join(format!("{}_{}_PVI.csv", project::file_stem(&pr.alignment), project::file_stem(&pr.name)));
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        civil_engine::history::write(&path, &texts.pvi).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let title = |what: &str| format!("Profile {what} Report — {} / {}", pr.alignment, pr.name);
        let pvi_html = crate::rptout::html_beside(&path, &texts.pvi, &title("PVI"), &p.name)?;
        let written = |suffix: &str, text: String| -> Result<std::path::PathBuf, String> {
            let path = p.dir.join("reports").join(format!("{}_{}_{suffix}.csv", project::file_stem(&pr.alignment), project::file_stem(&pr.name)));
            civil_engine::history::write(&path, &text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            crate::rptout::html_beside(&path, &text, &title(suffix), &p.name)?;
            Ok(path)
        };
        let stations = written("Stations", texts.stations)?;
        let curves = written("VerticalCurves", texts.curves)?;
        host.push_output(&format!("  HTML pages beside them, such as {}", pvi_html.display()));
        let with = texts.eg_name.as_ref().map(|n| format!(" with cut/fill against '{n}'")).unwrap_or_default();
        host.push_info(&format!(
            "Civil-OCS: reports of '{}' written: {}, {} ({} stations{with}) and {}.",
            pr.name,
            path.display(),
            stations.display(),
            texts.stations_len,
            curves.display()
        ));
        Ok(())
    });
}

/// A PVI report's command-line table and its three CSV texts. Everything
/// that can refuse (the stations, the EG= lookup) is done here, before
/// [`prof_report`] prints or writes: a refused report leaves no files.
struct ProfReportTexts {
    /// The PVI table, one line per PVI, as printed on the command line.
    output: Vec<String>,
    pvi: String,
    stations: String,
    curves: String,
    /// The EG profile the cut/fill is against.
    eg_name: Option<String>,
    /// The rows of the Stations CSV.
    stations_len: usize,
}

fn prof_report_texts(p: &Project, a: &Alignment, pr: &civil_engine::profile::ProfileData, args: &ProfReportArgs) -> Result<ProfReportTexts, String> {
    let rows = civil_engine::profile::pvi_report(&pr.pvis).map_err(|e| e.to_string())?;
    // The report files keep their millimetres; the lines on the command
    // line read as every shown number does (hunt 5, answer 2).
    let sta = |s: f64| draw::format_station(a.internal_to_station(s), 3);
    let shown = |s: f64| draw::format_station(a.internal_to_station(s), 2);
    let pct = |g: Option<f64>| g.map(|g| crate::report::f3(g * 100.0)).unwrap_or_default();
    let pct2 = |g: Option<f64>| g.map(|g| format!("{:.2}", g * 100.0)).unwrap_or_default();
    let mut output = Vec::new();
    let mut csv = String::from("PVI,Station,Elevation,GradeIn%,GradeOut%,Curve,Length,K,BVC Station,BVC Elevation,EVC Station,EVC Elevation,High/Low Station,High/Low Elevation\n");
    for (i, r) in rows.iter().enumerate() {
        let mut line = format!("{},{},{},{},{}", i + 1, sta(r.station), crate::report::f3(r.elevation), pct(r.grade_in), pct(r.grade_out));
        let mut out = format!("  {} {} elev {}", i + 1, shown(r.station), crate::report::f3(r.elevation));
        match &r.curve {
            Some(c) => {
                let f3 = crate::report::f3;
                let k = if c.k.is_finite() { f3(c.k) } else { String::new() };
                let hl = c.high_low.map(|(s, z)| (sta(s), f3(z))).unwrap_or_default();
                line += &format!(",{},{},{k},{},{},{},{},{},{}", c.kind, f3(c.length), sta(c.bvc.0), f3(c.bvc.1), sta(c.evc.0), f3(c.evc.1), hl.0, hl.1);
                out += &format!("  {} L={} K={k}  BVC {} {}  EVC {} {}", c.kind, f3(c.length), shown(c.bvc.0), f3(c.bvc.1), shown(c.evc.0), f3(c.evc.1));
                if let Some((s, z)) = c.high_low {
                    out += &format!("  {} point {} {}", if c.k.is_finite() && r.grade_out > r.grade_in { "low" } else { "high" }, shown(s), f3(z));
                }
            }
            None => line += ",,,,,,,,,",
        }
        if r.grade_in.is_some() || r.grade_out.is_some() {
            out += &format!("  grades {}% / {}%", pct2(r.grade_in), pct2(r.grade_out));
        }
        output.push(out);
        csv += &line;
        csv.push('\n');
    }
    let max_grade = p.criteria().max_grade;
    let failures = civil_engine::profile_design::check_profile(a, &pr.pvis, max_grade).map_err(|e| e.to_string())?;
    csv += &crate::report::profile_check_block(a, &failures, max_grade);
    // Stations: every STEP (displayed stations, as the alignment's
    // station report) inside the profile and the alignment, plus its points.
    let fg = pr.profile().map_err(|e| e.to_string())?;
    let (lo, hi) = (pr.pvis[0].station.max(a.internal_start()), pr.pvis[pr.pvis.len() - 1].station.min(a.internal_start() + a.length));
    let steps: Vec<f64> = if hi > lo {
        a.generate_stations(Some(a.internal_to_station(lo)), Some(a.internal_to_station(hi)), civil_engine::alignment::Increments::all(args.step), false)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|s| a.station_to_internal(s))
            .collect()
    } else {
        Vec::new()
    };
    let list = crate::report::profile_station_list(&pr.pvis, &steps)?;
    let all = p.profiles(&pr.alignment);
    let eg = match &args.eg {
        Some(n) => {
            let names: Vec<&str> = all.iter().map(|q| q.name.as_str()).collect();
            Some(find_named(&names, n).map(|i| &all[i]).ok_or_else(|| format!("'{}' has no profile '{n}' for EG=", pr.alignment))?)
        }
        None => all.iter().find(|q| matches!(q.source, civil_engine::profile::Source::Surface { .. }) && !q.name.eq_ignore_ascii_case(&pr.name)),
    };
    let eg_prof = eg.map(|q| q.profile()).transpose().map_err(|e| e.to_string())?;
    Ok(ProfReportTexts {
        output,
        pvi: csv,
        stations: crate::report::profile_stations_csv(&list, &fg, eg_prof.as_ref(), &sta),
        curves: crate::report::vertical_curve_report(&pr.pvis, &sta)?,
        eg_name: eg.map(|q| q.name.clone()),
        stations_len: list.len(),
    })
}

/// `RD_PROFREPORT`'s arguments as the typed form reads them.
#[derive(Debug, PartialEq)]
struct ProfReportArgs {
    name: String,
    /// ALIGN=, `_` read as a space.
    align: Option<String>,
    /// STEP=, 20 when not given.
    step: f64,
    /// EG=, `_` read as a space.
    eg: Option<String>,
}

/// `args` as `RD_PROFREPORT` reads them. Shared with [`ProfReportDialog`],
/// so its line reads as the typed form does.
fn prof_report_args(args: &str) -> Result<ProfReportArgs, String> {
    let (name, align, opts) = profile_opts(args, &["STEP", "EG"])?;
    if name.is_empty() {
        return Err("Name the profile (RD_PROFILELIST lists them).".into());
    }
    let step = opt_num(&opts, "STEP")?.unwrap_or(20.0);
    if step <= 0.0 {
        return Err("STEP= must be above 0.".into());
    }
    Ok(ProfReportArgs { name, align, step, eg: opt(&opts, "EG").map(str::to_owned) })
}

/// A project's profile as [`ProfReportDialog`] lists it.
#[derive(Debug, Clone, PartialEq)]
struct ListedProfile {
    alignment: String,
    name: String,
    /// A design (layout) profile, picked first.
    design: bool,
}

impl ListedProfile {
    fn label(&self) -> String {
        format!("{} (on {})", self.name, self.alignment)
    }
}

/// The bare `RD_PROFREPORT` dialog: the profile, STEP and the EG profile
/// for the cut/fill (by default its first surface profile other than the
/// one reported).
/// OK checks the values as the typed form would and dispatches it; a
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct ProfReportDialog {
    /// Every profile, by alignment.
    profiles: Vec<ListedProfile>,
    /// `profiles[profile]`.
    profile: usize,
    step: String,
    /// 0 is the default, then `profiles[eg - 1]`.
    eg: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl ProfReportDialog {
    fn new(profiles: Vec<ListedProfile>) -> Self {
        let profile = profiles.iter().position(|f| f.design).unwrap_or(0);
        Self { profiles, profile, step: "20".into(), eg: 0, error: None, closed: false }
    }

    /// `None` when the project has no profiles.
    fn from_project(p: &Project) -> Option<Self> {
        let profiles: Vec<ListedProfile> = p
            .alignments()
            .into_iter()
            .filter_map(|d| d.name)
            .flat_map(|a| {
                p.profiles(&a).into_iter().map(move |f| ListedProfile { alignment: a.clone(), design: f.source == civil_engine::profile::Source::Layout, name: f.name })
            })
            .collect();
        (!profiles.is_empty()).then(|| Self::new(profiles))
    }

    /// The profiles the ground list offers: the other profiles of the
    /// reported one's alignment, by their place in `profiles`.
    fn eg_rows(&self) -> Vec<usize> {
        let Some(f) = self.profiles.get(self.profile) else { return Vec::new() };
        (0..self.profiles.len()).filter(|i| *i != self.profile && self.profiles[*i].alignment == f.alignment).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Profile Reports").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let labels: Vec<String> = self.profiles.iter().map(ListedProfile::label).collect();
        // Hunt 4 (F): the reported profile's alignment has the ground
        // profile; the others' are not offered.
        let rows = self.eg_rows();
        let egs = std::iter::once("Automatic (the first ground profile other than the reported one)".to_owned()).chain(rows.iter().map(|i| self.profiles[*i].name.clone())).collect();
        d.with_control(DialogControl::InfoText {
            text: "Writes the profile's PVI, station and vertical-curve reports as CSV files to reports/ in the project, with the cut or fill against the ground profile.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile:".into(), options: labels, default_index: self.profile })
        .with_control(DialogControl::Text { id: "step".into(), label: "Station interval (m):".into(), default: self.step.clone() })
        .with_control(DialogControl::Choice { id: "eg".into(), label: "Ground profile (cut/fill against):".into(), options: egs, default_index: super::dialog_rules::narrowed_index(&rows, self.eg) })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("STEP", "Station interval"), ("ALIGN", "Alignment"), ("EG", "Ground profile")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // The ground list as shown: the rows of the profile before this answer.
        let rows = self.eg_rows();
        if let Some(DialogValue::Choice { index, .. }) = values.get("eg") {
            self.eg = super::dialog_rules::narrowed_read(&rows, *index);
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.profile = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("step") {
            self.step = t.trim().to_owned();
        }
        // Another profile chosen: a ground profile that is not one of its
        // alignment's others goes back to Automatic.
        if !self.eg_rows().contains(&self.eg.wrapping_sub(1)) {
            self.eg = 0;
        }
        let f = &self.profiles[self.profile];
        // One number, so the typed line's STEP= token is all of it.
        if self.step.is_empty() || self.step.split_whitespace().count() > 1 {
            return Err(format!("STEP='{}': one number above 0", self.step));
        }
        // The line reads the profile's name as words; = and # read as options and handles.
        let words = f.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != f.name || f.name.contains(['=', '#']) {
            return Err(format!("'{}': the typed line can't carry this profile's name (spaces between words, no = or #)", f.name));
        }
        // An option's value is one word: spaces as `_`, and a real `_` kept
        // (find_named reads it back; the check below refuses another object).
        let mut line = format!("RD_PROFREPORT {}", f.name);
        // ALIGN= only when another alignment has a profile of that name.
        let same = self.profiles.iter().filter(|q| q.name.eq_ignore_ascii_case(&f.name)).count();
        if same > 1 {
            let Some(a) = carried_token(&f.alignment) else {
                return Err(format!("'{}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no = or #)", f.alignment));
            };
            line += &format!(" ALIGN={a}");
        }
        line += &format!(" STEP={}", self.step);
        if self.eg > 0 {
            let eg = &self.profiles[self.eg - 1];
            if eg.alignment != f.alignment {
                return Err(format!("EG '{}' is on '{}', not on '{}'", eg.name, eg.alignment, f.alignment));
            }
            let Some(token) = carried_token(&eg.name) else {
                return Err(format!("'{}': the typed line can't carry this profile's name in EG= (single spaces between words; no = or #)", eg.name));
            };
            line += &format!(" EG={token}");
        }
        // The typed form's own checks, on the line OK would dispatch: the
        // names it reads are resolved as find_named resolves them.
        let read = prof_report_args(line.strip_prefix("RD_PROFREPORT ").unwrap())?;
        let mut aligns: Vec<&str> = self.profiles.iter().map(|q| q.alignment.as_str()).collect();
        aligns.sort_unstable();
        aligns.dedup();
        let read_align = read.align.as_deref().and_then(|t| find_named(&aligns, t).map(|i| aligns[i]));
        let align_ok = read.align.is_none() || read_align == Some(f.alignment.as_str());
        if read.name != f.name || !align_ok {
            return Err(format!("the typed line would read the profile as '{}'", read.name));
        }
        let eg_names: Vec<&str> = self.profiles.iter().filter(|q| q.alignment == f.alignment).map(|q| q.name.as_str()).collect();
        let read_eg = read.eg.as_deref().and_then(|t| find_named(&eg_names, t).map(|i| eg_names[i]));
        if self.eg > 0 && read_eg != Some(self.profiles[self.eg - 1].name.as_str()) {
            return Err("the typed line would read another EG profile".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for ProfReportDialog {
    /// Hunt 4 (F): the ground list follows the profile chosen, in the open
    /// dialog: it holds the other profiles of that profile's alignment.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["profile"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFREPORT  {e}. Fix the values:"),
            None => "RD_PROFREPORT  Profile reports:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_SECTIONREPORT [alignment] [GROUP=]`: section points of every surface
/// as CSV in `<project>/reports/<alignment>_<group>_Sections.csv`. Bare, with
/// a project open, [`SectionReportDialog`] asks for the alignment and its
/// sample line group; with no alignments it says so.
pub fn section_report(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SectionReportDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        // Unknown options are refused before any pick.
        let parsed = section_report_args(args)?;
        let mut opts: Vec<(String, String)> = parsed.group.map(|g| vec![("GROUP".to_string(), g)]).unwrap_or_default();
        let Some(alignment) = alignment_or_pick(host, "RD_SECTIONREPORT", &opts, parsed.hex, parsed.alignment)? else { return Ok(()) };
        let p = project::current(host)?;
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let g = sample_group(&p, &alignment, &mut opts)?;
        let (lines, surfaces) = group_sections(&p, &a, &g)?;
        if surfaces.is_empty() {
            return Err("The project has no surfaces to section.".into());
        }
        let surf: Vec<_> = surfaces.iter().map(|s| (s.name.as_str(), &s.tin)).collect();
        let sections = civil_engine::section::sections(&lines, &surf);
        // Lines that cross no surface at all write no rows: say so, as
        // RD_VOLUMES warns about lines that cross no ground.
        let crossless: Vec<(usize, f64)> = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| sections[*i].iter().all(|(_, runs)| runs.is_empty()))
            .map(|(i, l)| (i, l.station))
            .collect();
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}_{}_Sections.csv", project::file_stem(&alignment), project::file_stem(&g.name)));
        let csv = crate::sview::report(&lines, &sections);
        civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let html = crate::rptout::html_beside(&path, &csv, &format!("Section Points — {alignment} / {}", g.name), &p.name)?;
        host.push_output(&format!("  HTML: {}", html.display()));
        let mut msg = format!("Civil-OCS: {} × {} written to {}.", plural(lines.len(), "section"), plural(surfaces.len(), "surface"), path.display());
        if !crossless.is_empty() {
            msg.push_str(&format!(
                " {} ({}) cross no surface; they have no section points.",
                plural(crossless.len(), "sample line"),
                super::sections::station_runs(&crossless)
            ));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// `args` as `RD_SECTIONREPORT` reads them: the alignment (its name, or
/// `#<handle>` for a picked one) and GROUP. Shared with
/// [`SectionReportDialog`], so its line reads as the typed form does.
#[derive(Debug, PartialEq)]
struct SectionReportArgs {
    /// The words naming the alignment (empty when none was given).
    alignment: String,
    hex: Option<String>,
    /// GROUP= as given; the typed form reads `_` as a space.
    group: Option<String>,
}

fn section_report_args(args: &str) -> Result<SectionReportArgs, String> {
    let (mut opts, hex, alignment) = split_args(args);
    // The first GROUP= wins, as sample_group reads it; any other option is
    // unknown.
    let mut group = None;
    if let Some(i) = opts.iter().position(|(k, _)| k == "GROUP") {
        group = Some(opts.remove(i).1);
    }
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (GROUP)"));
    }
    Ok(SectionReportArgs { alignment, hex, group })
}

/// A sample line group as [`SectionReportDialog`] lists it.
#[derive(Debug, Clone, PartialEq)]
struct ListedSampleGroup {
    alignment: String,
    name: String,
}

impl ListedSampleGroup {
    fn label(&self) -> String {
        format!("{} (on {})", self.name, self.alignment)
    }
}

/// The bare `RD_SECTIONREPORT` dialog: the alignment and its sample line
/// group, with every alignment's groups listed (each labelled with its
/// alignment), and the report file the chosen pair writes. OK reads its line
/// back through [`section_report_args`] and the command's own refusals, then
/// dispatches it; a refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct SectionReportDialog {
    /// The project's named alignments.
    aligns: Vec<String>,
    /// Every alignment's sample line groups.
    groups: Vec<ListedSampleGroup>,
    /// Whether the project has any surface to section.
    has_surfaces: bool,
    /// `aligns[alignment]`.
    alignment: usize,
    /// `groups[group]`.
    group: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SectionReportDialog {
    /// Opens on the first alignment that has a sample line group (the first
    /// group), so the values shown are the ones the command can report on.
    fn new(aligns: Vec<String>, groups: Vec<ListedSampleGroup>, has_surfaces: bool) -> Self {
        let alignment = aligns.iter().position(|a| groups.iter().any(|g| g.alignment == *a)).unwrap_or(0);
        let group = aligns.get(alignment).and_then(|a| groups.iter().position(|g| g.alignment == *a)).unwrap_or(0);
        Self { aligns, groups, has_surfaces, alignment, group, error: None, closed: false }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        if aligns.is_empty() {
            return None;
        }
        let groups = aligns
            .iter()
            .flat_map(|a| p.sample_groups(a).into_iter().map(|g| ListedSampleGroup { alignment: a.clone(), name: g.name }))
            .collect();
        Some(Self::new(aligns, groups, !p.surfaces().is_empty()))
    }

    /// The group dropdown's labels. With no groups at all it says so; choosing
    /// that is refused on OK.
    fn group_options(&self) -> Vec<String> {
        if self.groups.is_empty() {
            return vec!["(no sample line groups — make them with RD_SAMPLELINES)".into()];
        }
        self.groups.iter().map(ListedSampleGroup::label).collect()
    }

    /// The report file for the values shown, or why there isn't one yet.
    fn report_file(&self) -> String {
        let Some(a) = self.aligns.get(self.alignment) else { return "No alignment to report.".into() };
        match self.groups.get(self.group) {
            Some(g) if g.alignment == *a => {
                format!("Report file: reports/{}_{}_Sections.csv", project::file_stem(a), project::file_stem(&g.name))
            }
            Some(_) => format!("The chosen group is on another alignment, so there is no report for '{a}' yet."),
            None => "No sample line groups yet: make them with RD_SAMPLELINES.".into(),
        }
    }

    fn dialog(&self) -> DialogDef {
        let groups = self.group_options();
        let group = self.group.min(groups.len().saturating_sub(1));
        let mut d = DialogDef::new("Section Report").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Writes the section points of every surface at each sample line (station, surface, offset, elevation) as a CSV file to reports/ in the project, replacing a file of the same name.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.aligns.clone(), default_index: self.alignment })
        .with_control(DialogControl::Choice {
            id: "group".into(),
            label: "Sample line group:".into(),
            options: groups,
            default_index: group,
        })
        .with_control(DialogControl::InfoText { text: self.report_file(), align_h: None })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GROUP", "Sample line group")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.alignment = choice("alignment", self.aligns.len(), self.alignment);
        self.group = choice("group", self.groups.len(), self.group.min(self.groups.len().saturating_sub(1)));
        let alignment = self.aligns[self.alignment].clone();
        // The typed line carries the alignment as words.
        let words = alignment.split_whitespace().collect::<Vec<_>>().join(" ");
        if alignment.is_empty() || words != alignment || alignment.contains(['=', '#']) {
            return Err(format!("'{alignment}': the typed line can't carry this alignment's name (single spaces, no = or #)"));
        }
        // The alignment's own groups, as sample_group reads them.
        let names: Vec<&str> = self.groups.iter().filter(|g| g.alignment == alignment).map(|g| g.name.as_str()).collect();
        if names.is_empty() {
            return Err(format!("'{alignment}' has no sample lines. Make them with RD_SAMPLELINES."));
        }
        let Some(g) = self.groups.get(self.group) else { return Err("there is no sample line group to report".into()) };
        if g.alignment != alignment {
            return Err(format!("'{alignment}' has no sample line group '{}'", g.name.replace('_', " ")));
        }
        let token = carried_token(&g.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this group's name (single spaces, no = or #)", g.name)
        })?;
        // The typed form reads GROUP= with `_` for spaces, so the token must
        // find this group and not another on the alignment.
        match find_named(&names, &token) {
            Some(i) if names[i] == g.name.as_str() => {}
            Some(_) => return Err(format!("'{}': the typed line reads it as another sample line group", g.name)),
            None => return Err(format!("'{alignment}' has no sample line group '{}'", g.name)),
        }
        if !self.has_surfaces {
            return Err("The project has no surfaces to section.".into());
        }
        let line = format!("RD_SECTIONREPORT {alignment} GROUP={token}");
        // The typed parser must read back the alignment and group the dialog
        // showed, not just any line.
        let read = section_report_args(line.strip_prefix("RD_SECTIONREPORT ").unwrap())?;
        if read.hex.is_some() || read.alignment != alignment || read.group.as_deref() != Some(token.as_str()) {
            return Err(format!("'{alignment}': the typed line would read the alignment or group differently"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SectionReportDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SECTIONREPORT  {e}. Fix the values:"),
            None => "RD_SECTIONREPORT  Section reports:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(d: &mut AlignReportDialog, align: usize, step: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("step".to_string(), DialogValue::Text(step.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn line(d: &mut AlignReportDialog, align: usize, step: &str) -> String {
        match submit(d, align, step) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    fn dialog() -> AlignReportDialog {
        AlignReportDialog::new(vec!["Main St".into(), "Ramp_2".into()])
    }

    /// All alignments first, then each named one, STEP at 20; the info
    /// names the CSVs; only with an alignment.
    #[test]
    fn align_report_dialog_fill() {
        let d = dialog();
        assert_eq!((d.choice, d.step.as_str()), (0, "20"));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Alignment Reports", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = ctrls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "alignment" => Some((options.clone(), *default_index)),
            _ => None,
        });
        assert_eq!(choice, Some((vec!["All alignments (*)".to_string(), "Main St".into(), "Ramp_2".into()], 0)));
        let step = ctrls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "step" => Some(default.clone()),
            _ => None,
        });
        assert_eq!(step.as_deref(), Some("20"));
        let info = ctrls.iter().any(|c| {
            matches!(c, DialogControl::InfoText { text, .. }
                if ["PI, element, station", "reports/ in the project"].iter().all(|f| text.contains(f)))
        });
        assert!(info);
        assert!(d.prompt().contains("Alignment reports"));
        let p = crate::project::tests::temp_project("alignreportfill");
        assert!(AlignReportDialog::from_project(&p).is_none());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp_2"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        let mut d = AlignReportDialog::from_project(&p).unwrap();
        d.aligns.sort();
        assert_eq!(d.aligns, ["Main St", "Ramp_2"]);
    }

    /// OK dispatches the typed form for the values shown, for one
    /// alignment or all; the typed parser reads it back exactly.
    #[test]
    fn align_report_dialog_lines() {
        let mut d = dialog();
        let l = line(&mut d, 0, "20");
        assert_eq!(l, "RD_ALIGNREPORT * STEP=20");
        assert_eq!(align_report_args(l.strip_prefix("RD_ALIGNREPORT ").unwrap()).unwrap(), ("*".to_string(), 20.0));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = dialog();
        let l = line(&mut d, 1, " 12.5 ");
        assert_eq!(l, "RD_ALIGNREPORT Main St STEP=12.5");
        assert_eq!(align_report_args(l.strip_prefix("RD_ALIGNREPORT ").unwrap()).unwrap(), ("Main St".to_string(), 12.5));
        let mut d = dialog();
        let l = line(&mut d, 2, "5");
        assert_eq!(align_report_args(l.strip_prefix("RD_ALIGNREPORT ").unwrap()).unwrap(), ("Ramp_2".to_string(), 5.0));
        // The typed form is unchanged: default STEP, case, a handle, words.
        assert_eq!(align_report_args("Main St").unwrap(), ("Main St".to_string(), 20.0));
        assert_eq!(align_report_args("step=7 *").unwrap(), ("*".to_string(), 7.0));
        assert_eq!(align_report_args("#1F").unwrap(), ("#1F".to_string(), 20.0));
        assert!(align_report_args("A STEP=0").unwrap_err().contains("STEP=0: needs a positive number"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn align_report_dialog_refusals_and_cancel() {
        for (s, want) in [
            ("", "Station interval: needs a positive number"),
            ("abc", "Station interval 'abc': needs a positive number"),
            ("0", "Station interval '0': needs a positive number"),
            ("-5", "Station interval '-5': needs a positive number"),
            ("inf", "Station interval 'inf': needs a positive number"),
            ("NaN", "Station interval 'NaN': needs a positive number"),
            ("1 2", "Station interval '1 2': one positive number"),
        ] {
            let mut d = dialog();
            assert!(matches!(submit(&mut d, 1, s), CommandStep::NeedPoint), "{s:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{s:?}: {:?}", d.error);
            assert_eq!((d.choice, d.step.as_str()), (1, s.trim()), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "step" && default == s.trim())));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Main #1", "A  B", "A\tB", " A", "STEP=5"] {
            let mut d = AlignReportDialog::new(vec![name.into()]);
            assert!(matches!(submit(&mut d, 1, "20"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        let mut d = AlignReportDialog::new(vec!["*".into()]);
        assert!(matches!(submit(&mut d, 1, "20"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("all alignments"));
        // A bad name doesn't stop all alignments.
        let mut d = AlignReportDialog::new(vec!["A=B".into()]);
        assert_eq!(line(&mut d, 0, "20"), "RD_ALIGNREPORT * STEP=20");
        let mut d = dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn listed(list: &[(&str, &str, bool)]) -> Vec<ListedProfile> {
        list.iter().map(|&(a, n, design)| ListedProfile { alignment: a.into(), name: n.into(), design }).collect()
    }

    /// EG and FG on Main St, Top Kerb and FG on Ramp_2.
    fn prof_dialog() -> ProfReportDialog {
        ProfReportDialog::new(listed(&[("Main St", "EG", false), ("Main St", "FG", true), ("Ramp_2", "Top Kerb", true), ("Ramp_2", "FG", true)]))
    }

    /// One answer, as the host gives it: the profile chosen in the open
    /// dialog first (the ground list then holds the other profiles of its
    /// alignment), then OK. `eg` is 0 for Automatic, else the place of the
    /// ground profile among `d.profiles`, plus one.
    fn prof_submit(d: &mut ProfReportDialog, profile: usize, step: &str, eg: usize) -> CommandStep {
        if profile != d.profile {
            let _ = d.on_dialog_action(super::super::dialog_rules::choice_event("profile", profile, &[]));
        }
        let shown = super::super::dialog_rules::narrowed_index(&d.eg_rows(), eg);
        assert_eq!(shown == 0, eg == 0, "profile {eg} is not offered as ground for profile {profile}");
        let v = std::collections::HashMap::from([
            ("profile".to_string(), DialogValue::Choice { index: profile, text: String::new() }),
            ("step".to_string(), DialogValue::Text(step.into())),
            ("eg".to_string(), DialogValue::Choice { index: shown, text: String::new() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn prof_line(d: &mut ProfReportDialog, profile: usize, step: &str, eg: usize) -> String {
        match prof_submit(d, profile, step, eg) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    fn prof_parsed(l: &str) -> ProfReportArgs {
        prof_report_args(l.strip_prefix("RD_PROFREPORT ").unwrap()).unwrap()
    }

    /// Every profile, labelled with its alignment, the first design one
    /// picked; STEP at 20; EG at its default; only with a profile.
    #[test]
    fn prof_report_dialog_fill() {
        let d = prof_dialog();
        assert_eq!((d.profile, d.step.as_str(), d.eg), (1, "20", 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Profile Reports", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == want => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        let labels = ["EG (on Main St)", "FG (on Main St)", "Top Kerb (on Ramp_2)", "FG (on Ramp_2)"].map(String::from).to_vec();
        assert_eq!(choice("profile"), Some((labels.clone(), 1)));
        // The ground list: the other profiles of FG's alignment (hunt 4:
        // Ramp_2's were offered too, and refused).
        assert_eq!(choice("eg"), Some((vec!["Automatic (the first ground profile other than the reported one)".to_string(), "EG".into()], 0)));
        // Another profile chosen in the open dialog: its alignment's.
        let mut other = prof_dialog();
        let values = [("eg", DialogValue::Choice { index: 1, text: "EG".into() })];
        let ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(shown) = other.on_dialog_action(super::super::dialog_rules::choice_event("profile", 2, &values)) else { panic!("the ground list follows the profile") };
        assert_eq!(super::super::dialog_rules::control_options(&shown, "eg")[1..], ["FG"]);
        assert_eq!(other.eg, 0, "Main St's EG is not Top Kerb's ground: Automatic");
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "step" && default == "20")));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. }
            if ["PVI, station and vertical-curve", "reports/ in the project"].iter().all(|f| text.contains(f)))));
        assert!(d.prompt().contains("Profile reports"));
        // No design profile: the first one.
        assert_eq!(ProfReportDialog::new(listed(&[("A", "EG", false), ("A", "EG2", false)])).profile, 0);

        let p = crate::project::tests::temp_project("profreportfill");
        assert!(ProfReportDialog::from_project(&p).is_none());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main St".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert!(ProfReportDialog::from_project(&p).is_none(), "an alignment without profiles");
        let pvis = vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(500.0, 2.0)];
        let prof = |name: &str, source| civil_engine::profile::ProfileData {
            name: name.into(),
            alignment: "Main St".into(),
            desc: None,
            source,
            pvis: pvis.clone(),
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        p.save_profile(&prof("FG", civil_engine::profile::Source::Layout)).unwrap();
        p.save_profile(&prof("EG", civil_engine::profile::Source::Surface { surface: "S".into(), offset: 0.0 })).unwrap();
        let d = ProfReportDialog::from_project(&p).unwrap();
        assert_eq!(d.profiles, listed(&[("Main St", "EG", false), ("Main St", "FG", true)]));
        assert_eq!(d.profile, 1);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly. ALIGN= only when the name is on two alignments.
    #[test]
    fn prof_report_dialog_lines() {
        let mut d = prof_dialog();
        let l = prof_line(&mut d, 0, "20", 0);
        assert_eq!(l, "RD_PROFREPORT EG STEP=20");
        assert_eq!(prof_parsed(&l), ProfReportArgs { name: "EG".into(), align: None, step: 20.0, eg: None });
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let l = prof_line(&mut prof_dialog(), 1, " 7.5 ", 1);
        assert_eq!(l, "RD_PROFREPORT FG ALIGN=Main_St STEP=7.5 EG=EG");
        assert_eq!(prof_parsed(&l), ProfReportArgs { name: "FG".into(), align: Some("Main_St".into()), step: 7.5, eg: Some("EG".into()) });
        let l = prof_line(&mut prof_dialog(), 2, "10", 4);
        assert_eq!(l, "RD_PROFREPORT Top Kerb STEP=10 EG=FG");
        assert_eq!(prof_parsed(&l), ProfReportArgs { name: "Top Kerb".into(), align: None, step: 10.0, eg: Some("FG".into()) });
        // Ramp_2's FG would need ALIGN=Ramp_2 (refused, below); with FG only on Ramp_2 it goes.
        let mut d = ProfReportDialog::new(listed(&[("Ramp_2", "FG", true), ("Ramp_2", "Top Kerb", true)]));
        let l = prof_line(&mut d, 0, "20", 2);
        assert_eq!(l, "RD_PROFREPORT FG STEP=20 EG=Top_Kerb");
        assert_eq!(prof_parsed(&l).eg.as_deref(), Some("Top_Kerb"));
        // ALIGN= keeps a real `_`: it reads back as that alignment.
        let mut d = prof_dialog();
        let l = prof_line(&mut d, 3, "20", 0);
        assert_eq!(l, "RD_PROFREPORT FG ALIGN=Ramp_2 STEP=20");
        assert_eq!(prof_parsed(&l).align.as_deref(), Some("Ramp_2"));

        // The typed form is unchanged.
        assert_eq!(prof_report_args("FG").unwrap(), ProfReportArgs { name: "FG".into(), align: None, step: 20.0, eg: None });
        assert_eq!(prof_report_args("Top Kerb align=Ramp_2 step=5 eg=EG_1").unwrap(), ProfReportArgs { name: "Top Kerb".into(), align: Some("Ramp_2".into()), step: 5.0, eg: Some("EG_1".into()) });
        assert_eq!(prof_report_args("STEP=5").unwrap_err(), "Name the profile (RD_PROFILELIST lists them).");
        assert_eq!(prof_report_args("FG STEP=0").unwrap_err(), "STEP= must be above 0.");
        assert_eq!(prof_report_args("FG STEP=x").unwrap_err(), "STEP=x: needs a number");
        assert!(prof_report_args("FG K=1").unwrap_err().starts_with("Unknown option 'K'"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn prof_report_dialog_refusals_and_cancel() {
        for (profile, step, eg, want) in [
            (1, "", 0, "Station interval: one number above 0"),
            (1, "abc", 0, "Station interval 'abc': needs a number"),
            (1, "0", 0, "Station interval must be above 0"),
            (1, "-5", 0, "Station interval must be above 0"),
            (1, "inf", 0, "Station interval 'inf': needs a number"),
            (1, "1 2", 0, "Station interval '1 2': one number above 0"),
        ] {
            let mut d = prof_dialog();
            assert!(matches!(prof_submit(&mut d, profile, step, eg), CommandStep::NeedPoint), "{step:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{step:?}: {:?}", d.error);
            assert_eq!((d.profile, d.step.as_str(), d.eg), (profile, step.trim(), eg), "kept");
            let def = d.modal_dialog().unwrap();
            let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "step" && default == step.trim())));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index, .. } if id == "eg" && *default_index == super::super::dialog_rules::narrowed_index(&d.eg_rows(), eg))));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Main #1", "A  B", " A", "STEP=5"] {
            let mut d = ProfReportDialog::new(listed(&[("Main", name, true)]));
            assert!(matches!(prof_submit(&mut d, 0, "20", 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this profile's name"), "{name:?}: {:?}", d.error);
        }
        // EG= keeps a real `_`: the stored profile's own spelling.
        let mut d = ProfReportDialog::new(listed(&[("Main", "FG", true), ("Main", "Old_EG", false)]));
        assert_eq!(prof_line(&mut d, 0, "20", 2), "RD_PROFREPORT FG STEP=20 EG=Old_EG");
        // A profile name with `_` goes as is (matched before `_` as a space).
        let mut d = ProfReportDialog::new(listed(&[("Main", "Old_EG", false)]));
        assert_eq!(prof_line(&mut d, 0, "20", 0), "RD_PROFREPORT Old_EG STEP=20");
        // With Old Ground beside Old_Ground, the underscore one reads
        // itself; the spaced one's token would find it, so it is refused.
        let both = listed(&[("Main", "FG", true), ("Main", "Old Ground", false), ("Main", "Old_Ground", false)]);
        assert_eq!(prof_line(&mut ProfReportDialog::new(both.clone()), 0, "20", 3), "RD_PROFREPORT FG STEP=20 EG=Old_Ground");
        let mut d = ProfReportDialog::new(both);
        assert!(matches!(prof_submit(&mut d, 0, "20", 2), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another EG profile"), "{:?}", d.error);
        // With Ramp 2 beside Ramp_2, ALIGN=Ramp_2 would read the twin.
        let aligns = listed(&[("Main St", "FG", true), ("Ramp_2", "FG", false), ("Ramp 2", "FG", false)]);
        let mut d = ProfReportDialog::new(aligns);
        assert!(matches!(prof_submit(&mut d, 2, "20", 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read the profile as"), "{:?}", d.error);

        let mut d = prof_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A refused report leaves no file behind: the EG= lookup is with the
    /// other refusals, before the command writes anything (the smoke test
    /// checks the real files too). The default EG is the surface profile.
    #[test]
    fn prof_report_eg_refusal_before_writing() {
        let p = crate::project::tests::temp_project("profreportegrefusal");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main St".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pvis = vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(500.0, 2.0)];
        let prof = |name: &str, source| civil_engine::profile::ProfileData {
            name: name.into(),
            alignment: "Main St".into(),
            desc: None,
            source,
            pvis: pvis.clone(),
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        let fg = prof("FG", civil_engine::profile::Source::Layout);
        p.save_profile(&fg).unwrap();
        p.save_profile(&prof("EG", civil_engine::profile::Source::Surface { surface: "S".into(), offset: 0.0 })).unwrap();
        let a = Alignment::new(&p.alignment("Main St").unwrap()).unwrap();
        let args = |eg: Option<&str>| ProfReportArgs { name: "FG".into(), align: None, step: 20.0, eg: eg.map(str::to_owned) };
        assert_eq!(prof_report_texts(&p, &a, &fg, &args(Some("Nope"))).err().unwrap(), "'Main St' has no profile 'Nope' for EG=");
        assert!(!p.dir.join("reports").exists(), "a refused report wrote a file");
        let t = prof_report_texts(&p, &a, &fg, &args(None)).unwrap();
        assert_eq!(t.eg_name.as_deref(), Some("EG"));
        assert!(t.stations.starts_with("Station,Point,Elevation,Grade%,EG Elevation,Cut/Fill (+ fill)\n"));
        assert!(t.curves.starts_with("PVI,PVI Station,"));
        assert!(t.pvi.starts_with("PVI,Station,Elevation,") && t.pvi.contains("Design checks"));
    }

    fn listed_groups(list: &[(&str, &str)]) -> Vec<ListedSampleGroup> {
        list.iter().map(|&(a, g)| ListedSampleGroup { alignment: a.into(), name: g.into() }).collect()
    }

    /// SL and Every 10 on Main St, SL on Ramp_2.
    fn section_dialog() -> SectionReportDialog {
        SectionReportDialog::new(vec!["Main St".into(), "Ramp_2".into()], listed_groups(&[("Main St", "SL"), ("Main St", "Every 10"), ("Ramp_2", "SL")]), true)
    }

    fn section_submit(d: &mut SectionReportDialog, alignment: usize, group: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: alignment, text: String::new() }),
            ("group".to_string(), DialogValue::Choice { index: group, text: String::new() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn section_line(d: &mut SectionReportDialog, alignment: usize, group: usize) -> String {
        match section_submit(d, alignment, group) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// Every alignment and every alignment's groups (each labelled with its
    /// own), the first pair with a group picked, and the report file shown.
    #[test]
    fn section_report_dialog_fill() {
        let d = section_dialog();
        assert_eq!((d.alignment, d.group), (0, 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Section Report", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |id: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id: i, options, default_index, .. } if i == id => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        assert_eq!(choice("alignment"), Some((vec!["Main St".to_string(), "Ramp_2".into()], 0)));
        assert_eq!(choice("group"), Some((vec!["SL (on Main St)".to_string(), "Every 10 (on Main St)".into(), "SL (on Ramp_2)".into()], 0)));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "Report file: reports/Main St_SL_Sections.csv")));
        assert!(d.prompt().contains("Section reports"));

        // No named alignments: no dialog. The first alignment with a group
        // opens (an earlier one without groups doesn't shadow it).
        let p = crate::project::tests::temp_project("sectionreportfill");
        assert!(SectionReportDialog::from_project(&p).is_none());
        p.save_alignment(&AlignmentData::default()).unwrap();
        assert!(SectionReportDialog::from_project(&p).is_none(), "an unnamed alignment");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp_2"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p.save_sample_group(&civil_engine::section::SampleLines::new("SL", "Ramp_2")).unwrap();
        let d = SectionReportDialog::from_project(&p).unwrap();
        assert_eq!((d.alignment, d.group), (1, 0), "the only pair with a group");
        assert_eq!(d.aligns, ["Main St", "Ramp_2"]);
        assert_eq!(d.group_options(), ["SL (on Ramp_2)"]);
        assert!(!d.has_surfaces);
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        p.save_surface(&SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
        assert!(SectionReportDialog::from_project(&p).unwrap().has_surfaces);
    }

    /// OK dispatches the typed form for the values shown, with spaces in a
    /// group as `_` and a real `_` kept; the typed parser reads it back.
    #[test]
    fn section_report_dialog_lines() {
        let mut d = section_dialog();
        let l = section_line(&mut d, 0, 0);
        assert_eq!(l, "RD_SECTIONREPORT Main St GROUP=SL");
        let a = section_report_args(l.strip_prefix("RD_SECTIONREPORT ").unwrap()).unwrap();
        assert_eq!(a, SectionReportArgs { alignment: "Main St".into(), hex: None, group: Some("SL".into()) });
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = section_dialog();
        assert_eq!(section_line(&mut d, 0, 1), "RD_SECTIONREPORT Main St GROUP=Every_10");
        let mut d = section_dialog();
        assert_eq!(section_line(&mut d, 1, 2), "RD_SECTIONREPORT Ramp_2 GROUP=SL");
        let mut d = SectionReportDialog::new(vec!["Main St".into()], listed_groups(&[("Main St", "Old_Ground")]), true);
        assert_eq!(section_line(&mut d, 0, 0), "RD_SECTIONREPORT Main St GROUP=Old_Ground");
        // The typed form is unchanged: a handle, words, case, and GROUP.
        assert_eq!(
            section_report_args("Main St GROUP=Every_10").unwrap(),
            SectionReportArgs { alignment: "Main St".into(), hex: None, group: Some("Every_10".into()) }
        );
        assert_eq!(section_report_args("#1F GROUP=SL").unwrap().hex.as_deref(), Some("1F"));
        assert_eq!(section_report_args("group=SL Main St").unwrap().group.as_deref(), Some("SL"));
        assert_eq!(section_report_args("Main St STEP=5").unwrap_err(), "Unknown option 'STEP' (GROUP)");
        assert_eq!(section_report_args("Main St GROUP=A GROUP=B").unwrap_err(), "Unknown option 'GROUP' (GROUP)");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn section_report_dialog_refusals_and_cancel() {
        // A group on another alignment: the typed group lookup would miss.
        let mut d = section_dialog();
        assert!(matches!(section_submit(&mut d, 0, 2), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("'Main St' has no sample line group 'SL'"));
        assert_eq!((d.alignment, d.group), (0, 2), "kept");
        let def = d.modal_dialog().unwrap();
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("on another alignment"))));
        assert!(d.prompt().contains("Fix the values"));
        // The alignment and group choices are the values it was given.
        let kept = |id: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(*default_index),
                _ => None,
            })
        };
        assert_eq!((kept("alignment"), kept("group")), (Some(0), Some(2)));

        // An alignment with no sample lines.
        let mut d = SectionReportDialog::new(vec!["A".into(), "B".into()], listed_groups(&[("B", "SL")]), true);
        assert_eq!((d.alignment, d.group), (1, 0), "opens on the pair with a group");
        assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("'A' has no sample lines. Make them with RD_SAMPLELINES."));
        assert_eq!(d.alignment, 0, "kept");
        // With no groups at all the dropdown says so and OK refuses.
        let mut d = SectionReportDialog::new(vec!["A".into()], vec![], true);
        assert_eq!(d.group_options(), ["(no sample line groups — make them with RD_SAMPLELINES)"]);
        assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no sample lines"));

        // No surfaces to section.
        let mut d = SectionReportDialog::new(vec!["A".into()], listed_groups(&[("A", "SL")]), false);
        assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("The project has no surfaces to section."));
        assert_eq!((d.alignment, d.group), (0, 0), "kept");

        // Names the typed line can't carry.
        for name in ["A=B", "#A", "Main #1", "A  B", " A"] {
            let mut d = SectionReportDialog::new(vec![name.into()], listed_groups(&[(name, "SL")]), true);
            assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{name:?}: {:?}", d.error);
        }
        for name in ["A=B", "#A", "Group #1", "A  B", " A"] {
            let mut d = SectionReportDialog::new(vec!["Main".into()], listed_groups(&[("Main", name)]), true);
            assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this group's name"), "{name:?}: {:?}", d.error);
        }
        // With Old Ground beside Old_Ground, the underscore one reads itself;
        // the spaced one's token would find it, so it is refused.
        let both = listed_groups(&[("Main", "Old Ground"), ("Main", "Old_Ground")]);
        assert_eq!(section_line(&mut SectionReportDialog::new(vec!["Main".into()], both.clone(), true), 0, 1), "RD_SECTIONREPORT Main GROUP=Old_Ground");
        let mut d = SectionReportDialog::new(vec!["Main".into()], both, true);
        assert!(matches!(section_submit(&mut d, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another sample line group"), "{:?}", d.error);

        let mut d = section_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad typed arguments to the reports: refused with a message, never a
    /// panic.
    #[test]
    fn bad_report_arguments_are_refused() {
        for a in ["STEP=0", "STEP=-1", "STEP=nan", "STEP=inf", "STEP=x"] {
            assert!(align_report_args(a).is_err(), "align_report_args({a:?})");
        }
        assert_eq!(align_report_args("Main STEP=25").unwrap(), ("Main".into(), 25.0));
        for a in ["", "STEP=0", "Main STEP=nan", "Main STEP=inf", "Main X=1"] {
            assert!(prof_report_args(a).is_err(), "prof_report_args({a:?})");
        }
        assert!(prof_report_args("FG ALIGN=Main STEP=10").is_ok());
        for a in ["X=1", "Main GROUP=A GROUP=B OTHER=1"] {
            assert!(section_report_args(a).is_err(), "section_report_args({a:?})");
        }
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = align_report_args(a);
            let _ = prof_report_args(a);
            let _ = section_report_args(a);
        }
    }
}
