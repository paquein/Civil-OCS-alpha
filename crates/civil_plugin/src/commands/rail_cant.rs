//! `RD_RAILCANT`: cant (superelevation) of a rail alignment (W20). The
//! maths is `civil_engine::rail_cant`; this is the command, its dialog and
//! the report. Settings are stored per alignment in `rail/<alignment>.json`,
//! and the project's `criteria.json` holds the defaults a new one starts
//! from. Nothing is drawn: like all project data, the cant lives in the
//! project and is recalculated from the alignment whenever the command runs.

use super::*;
use civil_engine::rail_cant::{self, CantCurve, RailSettings};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_RAILCANT`'s options, in dialog order (the last, STEP, is only for the
/// table).
const RAIL_KEYS: [&str; 7] = ["SPEED", "GAUGE", "MAXCANT", "MAXDEF", "GRADIENT", "TANGENT", "STEP"];

/// Table spacing when STEP is not given, m.
const DEFAULT_STEP: f64 = 20.0;

/// The table never has more rows than this.
const MAX_ROWS: f64 = 100_000.0;

/// Rows of the table shown in the command output (the report has them all).
const SHOWN_ROWS: usize = 60;

/// What the options say: the settings, the table step and whether to keep
/// the criteria part as the project's defaults.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RailArgs {
    pub(super) settings: RailSettings,
    pub(super) step: f64,
    pub(super) defaults: bool,
}

/// `RD_RAILCANT` options applied to `base`, then checked.
pub(super) fn rail_args(base: RailSettings, step: f64, opts: &[(String, String)]) -> Result<RailArgs, String> {
    let mut s = base;
    let mut step = step;
    let mut defaults = false;
    for (k, v) in opts {
        let num = || v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
        match k.as_str() {
            "SPEED" => s.design_speed_kmh = num()?,
            "GAUGE" => s.criteria.gauge_mm = num()?,
            "MAXCANT" => s.criteria.max_cant_mm = num()?,
            "MAXDEF" => s.criteria.max_deficiency_mm = num()?,
            "GRADIENT" => s.criteria.max_gradient = num()?,
            "TANGENT" => s.criteria.ramp_on_tangent = num()?,
            "STEP" => step = num()?,
            "DEFAULTS" => {
                defaults = match v.to_ascii_lowercase().as_str() {
                    "on" | "yes" | "1" => true,
                    "off" | "no" | "0" => false,
                    _ => return Err(format!("DEFAULTS={v}: use on or off")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (SPEED, GAUGE, MAXCANT, MAXDEF, GRADIENT, TANGENT, STEP, DEFAULTS)")),
        }
    }
    s.check().map_err(|e| e.replace("the design speed", "SPEED: the design speed"))?;
    if step <= 0.0 {
        return Err(format!("STEP={step}: the table spacing must be more than 0"));
    }
    Ok(RailArgs { settings: s, step, defaults })
}

/// The settings `RD_RAILCANT` starts from for alignment `name`: its stored
/// ones, or the project's defaults at its first design speed.
fn rail_base(p: &Project, name: &str, a: &Alignment) -> RailSettings {
    p.load_rail(name).unwrap_or_else(|| {
        let mut d = RailSettings { criteria: p.criteria().rail.unwrap_or_default(), ..Default::default() };
        if let Some(&(_, v)) = a.design_speeds.first() {
            d.design_speed_kmh = v;
        }
        d
    })
}

/// A station in the report file (its millimetres kept).
fn st(a: &Alignment, x: f64) -> String {
    draw::format_station(a.internal_to_station(x), 3)
}

/// A station on the command line, as every shown station (hunt 5, answer 2).
fn shown(a: &Alignment, x: f64) -> String {
    draw::format_station(a.internal_to_station(x), 2)
}

/// `RD_RAILCANT [alignment] [SPEED=<km/h>] [GAUGE=<mm>] [MAXCANT=<mm>]
/// [MAXDEF=<mm>] [GRADIENT=<mm/m>] [TANGENT=<fraction>] [STEP=<m>]
/// [DEFAULTS=on]`: the cant of a rail alignment (Civil 3D's rail cant,
/// metric). Starts from its stored settings (or the project's defaults),
/// saves them in `rail/<alignment>.json`, lists the curves and the cant
/// every STEP m (20), and writes `reports/<alignment>_Cant.csv`. DEFAULTS=on
/// also keeps the track width, limits and ramp settings as the project's defaults
/// for new alignments. `RD_RAILCANT <alignment> -` removes it. Bare, it
/// opens [`RailDialog`] (with no alignments it says so); with options and no
/// alignment, pick it. It writes project files only (nothing is drawn), so
/// it opens no undo step and leaves the drawing unmodified.
pub fn rail_cant(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match RailDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let (opts, hex, rest) = split_args(args);
        let (remove, rest) = match rest.strip_suffix('-') {
            Some(r) if r.is_empty() || r.ends_with(' ') => (true, r.trim_end().to_owned()),
            _ => (false, rest),
        };
        if remove && rest.is_empty() && hex.is_none() {
            project::current(host)?;
            PickAlignment { command: "RD_RAILCANT", args: "-".into() }.start(host);
            return Ok(());
        }
        let Some(name) = alignment_or_pick(host, "RD_RAILCANT", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let report_path = p.dir.join("reports").join(format!("{}_Cant.csv", project::file_stem(&name)));
        if remove {
            if !opts.is_empty() {
                return Err("RD_RAILCANT <alignment> - takes no options".into());
            }
            if !p.delete_rail(&name)? {
                return Err(format!("'{name}' has no rail cant"));
            }
            let _ = civil_engine::history::remove_file(&report_path);
            host.push_info(&format!("Civil-OCS: removed the rail cant of '{name}'."));
            return Ok(());
        }
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let RailArgs { settings: s, step, defaults } = rail_args(rail_base(&p, &name, &a), DEFAULT_STEP, &opts)?;
        if a.length / step > MAX_ROWS {
            return Err(format!("STEP={step}: that is more than {MAX_ROWS} table rows; use a larger step"));
        }
        let (curves, warnings) = rail_cant::calculate(&a, &s);
        let rows = rail_cant::table(&a, &curves, step);
        p.save_rail(&name, &s)?;
        if defaults {
            let mut c = p.criteria();
            c.rail = Some(s.criteria);
            p.save_criteria(&c)?;
        }
        let c = &s.criteria;
        host.push_output(&format!(
            "  {name}: {} km/h, track width G {} mm, max cant {} mm, max deficiency {} mm, max ramp {} mm/m, {:.0}% of a ramp without a spiral on the tangent",
            s.design_speed_kmh,
            c.gauge_mm,
            c.max_cant_mm,
            c.max_deficiency_mm,
            c.max_gradient,
            c.ramp_on_tangent * 100.0
        ));
        if curves.is_empty() {
            host.push_output("  No curve needs cant at this speed.");
        }
        for (i, k) in curves.iter().enumerate() {
            let side = if k.side == civil_engine::alignment::Side::Right { "right" } else { "left" };
            host.push_output(&format!(
                "  Curve {}: {} – {}, R {:.3} m {side}, equilibrium {:.1} mm, cant {:.1} mm, deficiency {:.1} mm, full cant {} – {}",
                i + 1,
                shown(&a, k.start),
                shown(&a, k.end),
                k.radius,
                k.equilibrium,
                k.cant,
                k.deficiency,
                shown(&a, k.full_start),
                shown(&a, k.full_end)
            ));
        }
        if !curves.is_empty() {
            host.push_output("  Station        Cant (mm)  Deficiency (mm)  Curve");
            for r in rows.iter().take(SHOWN_ROWS) {
                host.push_output(&format!("  {:<13} {:>10.1} {:>16.1}  {}", shown(&a, r.station), r.cant, r.deficiency, if r.curve > 0 { r.curve.to_string() } else { String::new() }));
            }
            if rows.len() > SHOWN_ROWS {
                host.push_output(&format!("  … {} more rows in the report.", rows.len() - SHOWN_ROWS));
            }
        }
        for w in &warnings {
            host.push_output(&format!("  Warning: {w}"));
        }
        if let Some(dir) = report_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        civil_engine::history::write(&report_path, rail_report(&a, &s, &curves, &rows, &warnings)).map_err(|e| format!("Cannot write {}: {e}", report_path.display()))?;
        host.push_info(&format!(
            "Civil-OCS: '{name}' has rail cant: {}, {}; report {}.{}",
            plural(curves.len(), "curve"),
            plural(warnings.len(), "warning"),
            report_path.display(),
            if defaults { " Saved as the project defaults." } else { "" }
        ));
        Ok(())
    });
}

/// `reports/<alignment>_Cant.csv`: the settings, the curves, then the cant
/// at every table station.
fn rail_report(a: &Alignment, s: &RailSettings, curves: &[CantCurve], rows: &[rail_cant::CantRow], warnings: &[String]) -> String {
    let c = &s.criteria;
    let mut out = String::from("DesignSpeed,Gauge,MaxCant,MaxDeficiency,MaxGradient,RampOnTangent\n");
    out += &format!("{},{},{},{},{},{:.4}\n\n", s.design_speed_kmh, c.gauge_mm, c.max_cant_mm, c.max_deficiency_mm, c.max_gradient, c.ramp_on_tangent);
    out += "Curve,Start,End,Side,Radius,Equilibrium,Cant,Deficiency,RampStart,FullStart,FullEnd,RampEnd\n";
    for (i, k) in curves.iter().enumerate() {
        let side = if k.side == civil_engine::alignment::Side::Right { "Right" } else { "Left" };
        out += &format!(
            "{},{},{},{side},{},{:.2},{:.2},{:.2},{},{},{},{}\n",
            i + 1,
            st(a, k.start),
            st(a, k.end),
            report::f3(k.radius),
            k.equilibrium,
            k.cant,
            k.deficiency,
            st(a, k.ramp_in_start),
            st(a, k.full_start),
            st(a, k.full_end),
            st(a, k.ramp_out_end)
        );
    }
    out += "\nStation,Cant,Deficiency,Curve\n";
    for r in rows {
        out += &format!("{},{:.2},{:.2},{}\n", st(a, r.station), r.cant, r.deficiency, if r.curve > 0 { r.curve.to_string() } else { String::new() });
    }
    if !warnings.is_empty() {
        out += "\nWarning\n";
        for w in warnings {
            out += &format!("\"{}\"\n", w.replace('"', "\"\""));
        }
    }
    out
}

/// The bare `RD_RAILCANT` dialog: the alignment and every option, with the
/// values the first alignment would start from shown. A field left empty
/// uses the chosen alignment's own stored (or default) value. If the
/// alignment was changed, OK refills the fields not edited with its own
/// values and asks again, instead of saving the first one's. OK builds the typed
/// line; "project defaults" adds `DEFAULTS=on`. A refusal reopens it with
/// the error.
struct RailDialog {
    aligns: Vec<(String, RailSettings)>,
    align: usize,
    /// The alignment whose settings the fields were filled from.
    shown: usize,
    values: [String; 7],
    defaults: bool,
    error: Option<String>,
    /// OK or Cancel was given (see [`CorridorDialog`]).
    closed: bool,
}

/// The dialog's fields for an alignment's settings, as `RAIL_KEYS`.
fn rail_fields(s: &RailSettings) -> [String; 7] {
    [s.design_speed_kmh, s.criteria.gauge_mm, s.criteria.max_cant_mm, s.criteria.max_deficiency_mm, s.criteria.max_gradient, s.criteria.ramp_on_tangent, DEFAULT_STEP].map(|x| x.to_string())
}

impl RailDialog {
    /// `None` without an alignment.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<(String, RailSettings)> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let a = Alignment::new(d).ok()?;
                let n = a.name.clone()?;
                let s = rail_base(p, &n, &a);
                Some((n, s))
            })
            .collect();
        (!aligns.is_empty()).then(|| {
            let values = rail_fields(&aligns[0].1);
            Self { aligns, align: 0, shown: 0, values, defaults: false, error: None, closed: false }
        })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Rail Cant").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not calculated: {e}"), align_h: None });
        }
        d = d
            .with_control(DialogControl::InfoText {
                text: "Metric. The values shown are the chosen alignment's (its stored settings, or the project's defaults); they follow the alignment until you edit them."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.aligns.iter().map(|(a, _)| a.clone()).collect(), default_index: self.align });
        let labels = ["Design speed (km/h):", "Track width G, rail centres (mm):", "Max cant (mm):", "Max cant deficiency (mm):", "Max ramp (mm per m):", "Ramp on tangent without a spiral (0 to 1):", "Table spacing (m):"];
        for ((k, label), v) in RAIL_KEYS.iter().zip(labels).zip(&self.values) {
            d = d.with_control(DialogControl::Text { id: k.to_lowercase(), label: label.into(), default: v.clone() });
        }
        d.with_control(DialogControl::Checkbox { id: "defaults".into(), label: "Keep the track width and limits as the project defaults".into(), default: self.defaults }).submit_label("Calculate")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        for (k, v) in RAIL_KEYS.iter().zip(&mut self.values) {
            match values.get(&k.to_lowercase()) {
                Some(DialogValue::Text(t)) => *v = t.split_whitespace().collect(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("defaults") {
            self.defaults = *b;
        }
        let (alignment, base) = &self.aligns[self.align];
        if self.align != self.shown {
            // The fields were the other alignment's: refill the untouched ones.
            let (old, new) = (rail_fields(&self.aligns[self.shown].1), rail_fields(base));
            self.shown = self.align;
            let mut changed = false;
            for ((v, o), n) in self.values.iter_mut().zip(&old).zip(new) {
                if v == o && *o != n {
                    *v = n;
                    changed = true;
                }
            }
            if changed {
                return Err(format!("the fields now show the settings of '{alignment}'; check them"));
            }
        }
        let opts: Vec<(String, String)> = RAIL_KEYS.iter().zip(&self.values).filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.to_string(), v.clone())).collect();
        rail_args(*base, DEFAULT_STEP, &opts)?;
        if let Some(e) = rest_name_refusal("alignment", alignment) {
            return Err(e);
        }
        let mut line = vec!["RD_RAILCANT".to_string()];
        line.extend(opts.iter().map(|(k, v)| format!("{k}={v}")));
        if self.defaults {
            line.push("DEFAULTS=on".into());
        }
        line.push(alignment.clone());
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for RailDialog {
    /// Hunt (pattern 1): the untouched fields follow the alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_RAILCANT  {e}. Fix the values:"),
            None => "RD_RAILCANT  Rail cant:".into(),
        }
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
    use crate::project::tests::temp_project;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::rail_cant::RailCriteria;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;

    fn opts(s: &str) -> Vec<(String, String)> {
        split_args(s).0
    }

    /// 500 m north, a 1000 m curve to the right with 40 m spirals, 500 m on,
    /// with a design speed of 90 km/h.
    fn rail_alignment(p: &Project) -> Alignment {
        let mut mid = Pi::new(Point::new(500.0, 0.0), Some(1000.0));
        mid.spiral_in = 40.0;
        mid.spiral_out = 40.0;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), mid, Pi::new(Point::new(1000.0, 500.0), None)];
        let data = AlignmentData {
            name: Some("Main".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&pis).unwrap(),
            design_speeds: vec![DesignSpeed { station: 0.0, speed_kmh: 90.0 }],
            ..Default::default()
        };
        p.save_alignment(&data).unwrap();
        Alignment::new(&data).unwrap()
    }

    #[test]
    fn options_are_read_and_checked() {
        let a = rail_args(RailSettings::default(), DEFAULT_STEP, &opts("SPEED=120 GAUGE=1500 MAXCANT=160 MAXDEF=90 GRADIENT=1.5 TANGENT=0.25 STEP=10 DEFAULTS=on")).unwrap();
        assert_eq!(a.settings.design_speed_kmh, 120.0);
        assert_eq!(a.settings.criteria, RailCriteria { gauge_mm: 1500.0, max_cant_mm: 160.0, max_deficiency_mm: 90.0, max_gradient: 1.5, ramp_on_tangent: 0.25 });
        assert_eq!((a.step, a.defaults), (10.0, true));
        let none = rail_args(RailSettings::default(), DEFAULT_STEP, &[]).unwrap();
        assert_eq!((none.settings, none.step, none.defaults), (RailSettings::default(), 20.0, false));
        for (bad, why) in [
            ("SPEED=fast", "needs a number"),
            ("SPEED=0", "design speed"),
            ("GAUGE=0", "gauge"),
            ("MAXCANT=-5", "maximum cant"),
            ("MAXDEF=-1", "deficiency"),
            ("GRADIENT=0", "gradient"),
            ("TANGENT=2", "tangent"),
            ("STEP=0", "spacing"),
            ("DEFAULTS=maybe", "on or off"),
            ("COLOR=red", "Unknown option"),
        ] {
            let e = rail_args(RailSettings::default(), DEFAULT_STEP, &opts(bad)).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn a_new_alignment_starts_from_the_project_defaults_at_its_design_speed() {
        let p = temp_project("rail-base");
        let a = rail_alignment(&p);
        let s = rail_base(&p, "Main", &a);
        assert_eq!((s.design_speed_kmh, s.criteria), (90.0, RailCriteria::default()));
        // Project defaults change what it starts from; stored settings win.
        let mine = RailCriteria { gauge_mm: 1600.0, max_cant_mm: 140.0, ..Default::default() };
        p.save_criteria(&crate::project::ProfileCriteria { rail: Some(mine), ..p.criteria() }).unwrap();
        assert_eq!(rail_base(&p, "Main", &a).criteria, mine);
        let stored = RailSettings { design_speed_kmh: 60.0, criteria: RailCriteria { gauge_mm: 1000.0, ..mine } };
        p.save_rail("Main", &stored).unwrap();
        assert_eq!(rail_base(&p, "Main", &a), stored);
    }

    #[test]
    fn the_rail_defaults_and_the_max_grade_keep_each_other() {
        let p = temp_project("rail-criteria");
        p.save_criteria(&crate::project::ProfileCriteria { max_grade: Some(6.0), ..Default::default() }).unwrap();
        let mine = RailCriteria { gauge_mm: 1600.0, ..Default::default() };
        p.save_criteria(&crate::project::ProfileCriteria { rail: Some(mine), ..p.criteria() }).unwrap();
        let c = p.criteria();
        assert_eq!((c.max_grade, c.rail), (Some(6.0), Some(mine)));
        // An older criteria.json (grade only) still reads.
        std::fs::write(p.dir.join("criteria.json"), r#"{"maxGrade": 4.0}"#).unwrap();
        assert_eq!((p.criteria().max_grade, p.criteria().rail), (Some(4.0), None));
    }

    #[test]
    fn settings_are_saved_removed_moved_and_renamed_with_the_alignment() {
        let p = temp_project("rail-files");
        rail_alignment(&p);
        let s = RailSettings { design_speed_kmh: 110.0, ..Default::default() };
        p.save_rail("Main", &s).unwrap();
        assert_eq!(p.load_rail("Main"), Some(s));
        // Rename carries it.
        let data = p.alignment("Main").unwrap();
        p.rename_alignment(&data, "Line 1").unwrap();
        assert_eq!(p.load_rail("Line 1"), Some(s));
        assert!(p.load_rail("Main").is_none());
        // Delete moves it to align/deleted/ with the rest.
        let bin = p.delete_alignment("Line 1").unwrap();
        assert!(bin.join("Line 1.rail.json").exists(), "{}", bin.display());
        assert!(p.load_rail("Line 1").is_none());
        // Removing settings that are not there says so.
        assert_eq!(p.delete_rail("Line 1"), Ok(false));
        p.save_rail("Line 1", &s).unwrap();
        assert_eq!(p.delete_rail("Line 1"), Ok(true));
    }

    #[test]
    fn the_report_has_the_curves_the_stations_and_the_warnings() {
        let p = temp_project("rail-report");
        let a = rail_alignment(&p);
        let s = RailSettings { design_speed_kmh: 120.0, criteria: RailCriteria { gauge_mm: 1500.0, max_cant_mm: 160.0, ..Default::default() } };
        let (curves, warnings) = rail_cant::calculate(&a, &s);
        let rows = rail_cant::table(&a, &curves, 100.0);
        let csv = rail_report(&a, &s, &curves, &rows, &warnings);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "DesignSpeed,Gauge,MaxCant,MaxDeficiency,MaxGradient,RampOnTangent");
        assert_eq!(lines[1], "120,1500,160,100,2,0.5000");
        // Hand figures: E 169.95, cant 69.95, deficiency 100.00 on R 1000.
        let curve = lines.iter().find(|l| l.starts_with("1,")).unwrap();
        assert!(curve.contains(",Right,1000.000,169.95,69.95,100.00,"), "{curve}");
        let i = lines.iter().position(|l| *l == "Station,Cant,Deficiency,Curve").unwrap();
        assert!(lines[i + 1].starts_with("0+000.000,0.00,0.00,"), "{}", lines[i + 1]);
        assert!(csv.contains(",69.95,100.00,1\n"), "the full-cant rows are curve 1");
        // The 40 m spiral is steeper than 2 mm/m: 69.95 / 40 = 1.75 is not, so no warning.
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    fn submit(d: &mut RailDialog, i: usize, vals: [&str; 7], defaults: bool) -> CommandStep {
        let mut v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: i, text: String::new() }), ("defaults".to_string(), DialogValue::Bool(defaults))]);
        for (k, x) in RAIL_KEYS.iter().zip(vals) {
            v.insert(k.to_lowercase(), DialogValue::Text(x.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn the_dialog_builds_the_typed_line_and_never_dispatches_into_a_pick() {
        let p = temp_project("rail-dialog");
        rail_alignment(&p);
        assert!(RailDialog::from_project(&temp_project("rail-dialog-empty")).is_none());
        let mut d = RailDialog::from_project(&p).unwrap();
        assert!(d.modal_dialog().is_some());
        // Prefilled from the alignment: its design speed and the defaults.
        assert_eq!(d.values.to_vec(), ["90", "1500", "150", "100", "2", "0.5", "20"]);
        // Empty fields are left off the line, so the alignment's own apply.
        let line = match submit(&mut d, 0, ["120", "", "", "", "", "", "10"], true) {
            CommandStep::Dispatch(l) => l,
            other => panic!("{other:?}"),
        };
        assert_eq!(line, "RD_RAILCANT SPEED=120 STEP=10 DEFAULTS=on Main");
        assert!(d.modal_dialog().is_none(), "the dialog is done after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // The line runs through the typed form's parser.
        let (o, hex, rest) = split_args(line.strip_prefix("RD_RAILCANT ").unwrap());
        assert!(hex.is_none() && rest == "Main");
        assert!(rail_args(RailSettings::default(), DEFAULT_STEP, &o).unwrap().defaults);
        // A bad value reopens it with the reason; Cancel just ends.
        let mut d = RailDialog::from_project(&p).unwrap();
        assert!(matches!(submit(&mut d, 0, ["0", "", "", "", "", "", ""], false), CommandStep::NeedPoint));
        assert!(d.prompt().contains("design speed") && d.modal_dialog().is_some());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    #[test]
    fn changing_the_alignment_refills_untouched_fields_and_asks_again() {
        let p = temp_project("rail-dialog-switch");
        rail_alignment(&p);
        let mut other = p.alignments()[0].clone();
        other.name = Some("Other".into());
        other.design_speeds = vec![DesignSpeed { station: 0.0, speed_kmh: 60.0 }];
        p.save_alignment(&other).unwrap();
        let mut d = RailDialog::from_project(&p).unwrap();
        let first = d.aligns[0].0.clone();
        let second = d.aligns[1].0.clone();
        let speed = |n: &str| if n == "Main" { "90" } else { "60" };
        assert_eq!(d.values[0], speed(&first));
        // OK with the other alignment and untouched fields: refilled, not saved.
        let vals = ["", "", "", "", "", "", ""];
        let mut v = d.values.clone();
        let step = submit(&mut d, 1, [&v[0], &v[1], &v[2], &v[3], &v[4], &v[5], &v[6]], false);
        assert!(matches!(step, CommandStep::NeedPoint), "{step:?}");
        assert_eq!(d.values[0], speed(&second));
        assert!(d.prompt().contains(&second));
        // OK again dispatches the second alignment with its own value.
        v = d.values.clone();
        let _ = vals;
        match submit(&mut d, 1, [&v[0], &v[1], &v[2], &v[3], &v[4], &v[5], &v[6]], false) {
            CommandStep::Dispatch(l) => assert!(l.contains(&format!("SPEED={}", speed(&second))) && l.ends_with(&second), "{l}"),
            other => panic!("{other:?}"),
        }
    }

    // --- The command on a fake host (bug hunt 37, #2280) ---

    use crate::project::{Project, Settings};

    /// The closest host these tests can build: a real `CadDocument`, layers
    /// and the command line. Rail cant draws nothing, so that is all.
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        undo: Vec<String>,
        infos: Vec<String>,
        errors: Vec<String>,
        dirty: bool,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), dirty: false }
        }
    }

    impl HostApi for TestHost {
        fn tab_index(&self) -> usize {
            0
        }
        fn document(&self) -> &Document {
            &self.doc
        }
        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }
        fn add_entity(&mut self, entity: EntityType) -> Handle {
            self.doc.add_entity(entity).expect("add entity")
        }
        fn add_layer(&mut self, config: LayerConfig) -> Option<Handle> {
            self.layers.push(config.name);
            None
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            crate::fake_xdata::read_on_entity(&self.doc, handle, app_name)
        }
        fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
            crate::fake_xdata::write_on_entity(&mut self.doc, handle, record)
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_on_entity(&mut self.doc, handle, app_name)
        }
        fn push_undo(&mut self, label: &str) {
            self.undo.push(label.into());
        }
        fn set_dirty(&mut self) {
            self.dirty = true;
        }
        fn push_info(&mut self, msg: &str) {
            self.infos.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.infos.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.into());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }
        fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn ensure_plugin_state_any(
            &mut self,
            _plugin_id: &'static str,
            _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
            Box::new(CadDocumentReader(&self.doc))
        }
    }

    /// Point the plugin's settings at `p` for the duration of `f`, then put
    /// `$XDG_CONFIG_HOME` back. Serialised against the other tests that do
    /// this, so the user's settings are never read or written.
    fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-config-hunt37");
        let old = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        Settings { projects_root: p.dir.parent().expect("a project under a root").to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();
        let out = f();
        match old {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        out
    }

    /// Rail cant is project data: no drawing change, so the command must not
    /// open an undo step or mark the drawing modified. It used to do both,
    /// leaving an Undo entry that changed nothing on screen.
    #[test]
    fn rail_cant_is_a_project_change_with_no_undo_step() {
        let p = temp_project("rail-undo");
        rail_alignment(&p);
        with_config(&p, || {
            let mut host = TestHost::new();
            rail_cant(&mut host, "Main SPEED=90");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert!(p.load_rail("Main").is_some(), "the settings were saved");
            assert!(host.undo.is_empty(), "no drawing change, so no undo step: {:?}", host.undo);
            assert!(!host.dirty, "the drawing was not modified");
            // Removing it is a project change only too.
            rail_cant(&mut host, "Main -");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert!(p.load_rail("Main").is_none(), "the settings were removed");
            assert!(host.undo.is_empty(), "no drawing change, so no undo step: {:?}", host.undo);
            assert!(!host.dirty, "the drawing was not modified");
        });
    }
}
