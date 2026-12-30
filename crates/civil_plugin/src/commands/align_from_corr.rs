//! `RD_ALIGNFROMCORR`: Civil 3D's Create Alignment from Corridor. An
//! all-line, plan-only alignment through one run of a corridor feature
//! line, in the baseline's direction.

use super::*;
use civil_engine::corridor::{CorridorData, FeatureLineRun};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The line builder's own gap (metres): two points this close would lose
/// their line silently, so the command refuses them instead.
const SAME_POINT: f64 = 1e-6;

/// `RD_ALIGNFROMCORR`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct FromCorrArgs {
    /// The corridor's name as typed (empty: the only corridor).
    corridor: String,
    code: Option<String>,
    /// The 1-based run number.
    run: Option<usize>,
    /// The new alignment's name, `_` read as a space.
    name: Option<String>,
}

/// `args` as `RD_ALIGNFROMCORR` reads them. Shared with
/// [`AlignFromCorrDialog`], so its line reads as the typed form does.
fn from_corr_args(args: &str) -> Result<FromCorrArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("This command takes no drawing pick; name the corridor.".into());
    }
    let mut out = FromCorrArgs { corridor: rest, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "CODE" => out.code = Some(v.clone()),
            "RUN" => {
                let n = v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| format!("RUN={v}: give a run number from 1"))?;
                out.run = Some(n);
            }
            "NAME" => out.name = Some(v.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")),
            _ => return Err(format!("Unknown option '{k}' (CODE, RUN, NAME)")),
        }
    }
    Ok(out)
}

/// The corridor `name` means among `all` (exact first, then `_` as a
/// space); with no name, the project's only corridor.
pub(super) fn corridor_named<'a>(all: &'a [CorridorData], name: &str) -> Result<&'a CorridorData, String> {
    let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
    match find_named(&names, name.trim()) {
        Some(i) => Ok(&all[i]),
        None if name.trim().is_empty() && all.len() == 1 => Ok(&all[0]),
        None if name.trim().is_empty() => Err(format!("Name the corridor: {}.", names.join(", "))),
        None => Err(format!("No corridor '{name}' (corridors: {}).", names.join(", "))),
    }
}

/// The corridor's feature lines, each code's runs with their stations, or
/// why the corridor can't be built.
pub(super) fn corridor_features(p: &Project, c: &CorridorData) -> Result<Vec<(String, Vec<FeatureLineRun>)>, String> {
    let context = |e: String| format!("Corridor '{}': {e}", c.name);
    let data = p.alignment_stored(&c.alignment).map_err(context)?;
    let a = Alignment::new(&data).map_err(|e| context(e.to_string()))?;
    let surfaces = p.surfaces();
    let inp = corridor_inputs(p, c, &surfaces).map_err(context)?;
    let secs = inp.build(&a, c).map_err(context)?;
    Ok(civil_engine::corridor::feature_line_runs(&secs))
}

/// An all-line alignment, plan only (Z dropped), through `run`'s points in
/// baseline order, named `name`; or why it can't be made. Two consecutive
/// points in one place would lose their line silently, so they are refused.
fn alignment_through(run: &FeatureLineRun, name: &str) -> Result<AlignmentData, String> {
    if run.points.len() < 2 {
        return Err(format!("The feature line run has {}; an alignment needs at least 2 (nothing saved).", plural(run.points.len(), "point")));
    }
    if run.points.iter().any(|(p, _)| !p.n.is_finite() || !p.e.is_finite()) {
        return Err("The feature line has a point that is not a finite number (nothing saved).".into());
    }
    for (i, w) in run.points.windows(2).enumerate() {
        if w[0].0.distance(w[1].0) <= SAME_POINT {
            let at = run.stations.get(i + 1).map(|s| format!(" (at station {})", draw::format_station(*s, 2))).unwrap_or_default();
            return Err(format!("The feature line has two points in the same place{at}; an all-line alignment can't pass through both (nothing saved)."));
        }
    }
    let pis: Vec<Pi> = run.points.iter().map(|&(p, _)| Pi::new(p, None)).collect();
    let geom = build::from_pis(&pis).map_err(|e| format!("{e}; nothing saved."))?;
    let data = AlignmentData { name: Some(name.to_owned()), sta_start: Some(0.0), coord_geom: geom, ..Default::default() };
    Alignment::new(&data).map_err(|e| format!("{e}; nothing saved."))?;
    Ok(data)
}

/// Why `name` can't be a new alignment's name: blank, or one an alignment
/// already has (`_` is not read as a space for stored names).
fn new_name_refusal(p: &Project, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some("NAME=: needs a new alignment's name".into());
    }
    let existing: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    find_stored(&existing, name).map(|_| format!("An alignment named '{name}' already exists; choose another NAME= (nothing saved)."))
}

/// `RUN=1 (0+000.00 to 0+050.00, 50.00 m), RUN=2 …` for a refusal.
fn run_list(runs: &[FeatureLineRun]) -> String {
    runs.iter()
        .enumerate()
        .map(|(i, r)| {
            let (first, last) = (r.stations.first().copied().unwrap_or(0.0), r.stations.last().copied().unwrap_or(0.0));
            format!("RUN={} ({} to {}, {:.2} m)", i + 1, draw::format_station(first, 2), draw::format_station(last, 2), r.length())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One run's label for the dialog's run choice:
/// `1: 0+000.00 to 0+050.00 (50.00 m)`; the refusal list is [`run_list`]'s.
fn run_label(n: usize, r: &FeatureLineRun) -> String {
    let first = r.stations.first().copied().unwrap_or(0.0);
    let last = r.stations.last().copied().unwrap_or(0.0);
    format!("{n}: {} to {} ({:.2} m)", draw::format_station(first, 2), draw::format_station(last, 2), r.length())
}

/// `RD_ALIGNFROMCORR <corridor> CODE=<code> [RUN=<n>] NAME=<new>`: an
/// **alignment from a corridor feature line** (Civil 3D's Create Alignment
/// from Corridor), all lines through the run's points in the baseline's
/// direction, plan only (Z dropped). Saved in the project and drawn in one
/// undo group. A corridor built in regions gives a code several runs: one
/// is taken with `RUN=`, and without it the runs are listed with their
/// stations and lengths. An unknown code lists the codes. An existing
/// alignment's name, a run of fewer than 2 points and two points in one
/// place are refused. Bare, it opens [`AlignFromCorrDialog`] for the
/// corridor, the code, the run and the name; OK takes no drawing pick.
pub fn align_from_corr(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let corridors = p.corridors();
        if corridors.is_empty() {
            return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name));
        }
        if args.trim().is_empty() {
            // The dialog opens with a real, free name (user, 2026-11-25).
            let mut d = AlignFromCorrDialog::from_project(&p, corridors);
            d.name = d.suggestion();
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let a = from_corr_args(args)?;
        run_align_from_corr(host, &p, &corridors, &a)
    });
}

/// [`align_from_corr`]'s body: find the corridor, its code and run, make
/// the alignment, save it and draw it in one undo group.
fn run_align_from_corr(host: &mut dyn HostApi, p: &Project, corridors: &[CorridorData], a: &FromCorrArgs) -> Result<(), String> {
    let c = corridor_named(corridors, &a.corridor)?;
    let name = a.name.clone().unwrap_or_default();
    if let Some(e) = new_name_refusal(p, &name) {
        return Err(e);
    }
    let features = corridor_features(p, c)?;
    if features.is_empty() {
        return Err(format!("Corridor '{}' has no feature lines to make an alignment from.", c.name));
    }
    let codes: Vec<&str> = features.iter().map(|(n, _)| n.as_str()).collect();
    let code = match a.code.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        Some(x) => x,
        None => return Err(format!("CODE=<code> is needed (codes: {}).", codes.join(", "))),
    };
    let i = find_named(&codes, code).ok_or_else(|| format!("Corridor '{}' has no feature line code '{code}' (codes: {}).", c.name, codes.join(", ")))?;
    let (code_name, runs) = &features[i];
    let (run, which) = match a.run {
        Some(n) => match runs.get(n - 1) {
            Some(r) => (r, n),
            None => return Err(format!("RUN={n}: '{}' has {} in corridor '{}' (1 to {}).", code_name, plural(runs.len(), "run"), c.name, runs.len())),
        },
        None if runs.len() == 1 => (&runs[0], 1),
        None => return Err(format!("'{}' has {} runs in corridor '{}'; give RUN=: {}.", code_name, runs.len(), c.name, run_list(runs))),
    };
    let data = alignment_through(run, &name).map_err(|e| format!("Corridor '{}', feature line '{}', run {which}: {e}", c.name, code_name))?;
    p.save_alignment(&data)?;
    host.push_undo(&undo_cmd("RD_ALIGNFROMCORR"));
    draw_alignment(host, &data)?;
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "Civil-OCS: alignment '{name}' from corridor '{}', feature line '{}' (run {which} of {}): {} lines, {} to {}, plan only (Z dropped).",
        c.name,
        code_name,
        runs.len(),
        data.coord_geom.len(),
        draw::format_station(run.stations.first().copied().unwrap_or(0.0), 2),
        draw::format_station(run.stations.last().copied().unwrap_or(0.0), 2),
    ));
    Ok(())
}

/// The bare (or no-argument) `RD_ALIGNFROMCORR` dialog: the corridor, its
/// feature-line code, the run and the new alignment's name. OK checks them
/// as the typed form does and dispatches it; it takes no drawing pick. The
/// host can't refresh the choices while the dialog is open, so an OK with
/// another corridor (or code) reopens it showing that one's codes (or runs),
/// to be checked.
struct AlignFromCorrDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    corridors: Vec<CorridorData>,
    chosen: usize,
    /// The chosen corridor's feature lines, or why they can't be read.
    features: Result<Vec<(String, Vec<FeatureLineRun>)>, String>,
    /// The code whose runs the run choice shows.
    shown_code: usize,
    code: usize,
    run: usize,
    /// The new alignment's name as typed (single-spaced words).
    name: String,
    error: Option<String>,
    /// OK or Cancel was given (see [`CorridorDialog`]).
    closed: bool,
}

impl AlignFromCorrDialog {
    /// The name the dialog suggests for the chosen corridor: `<corridor>
    /// Edge`, numbered when the project has that alignment.
    fn suggestion(&self) -> String {
        let taken: Vec<String> = self.project.alignments().into_iter().filter_map(|a| a.name).collect();
        unique_name(&format!("{} Edge", self.corridors[self.chosen].name), &taken)
    }

    fn from_project(p: &Project, corridors: Vec<CorridorData>) -> Self {
        let features = corridor_features(p, &corridors[0]);
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            corridors,
            chosen: 0,
            features,
            shown_code: 0,
            code: 0,
            run: 0,
            name: String::new(),
            error: None,
            closed: false,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Alignment: From Corridor").width(480.0);
        let failure = self.error.clone().or_else(|| self.features.as_ref().err().cloned());
        if let Some(e) = failure {
            d = d.with_control(DialogControl::InfoText { text: format!("Not made: {e}"), align_h: None });
        }
        d = d
            .with_control(DialogControl::InfoText {
                text: "An all-line alignment, plan only (Z dropped), through one run of a corridor feature line, in the baseline's \
                       direction. It is saved in the project and drawn. A corridor built in regions gives a code several runs to \
                       choose from."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::Choice {
                id: "corridor".into(),
                label: "Corridor:".into(),
                options: self.corridors.iter().map(|c| c.name.clone()).collect(),
                default_index: self.chosen,
            });
        if let Ok(features) = &self.features {
            if !features.is_empty() {
                let code = self.code.min(features.len() - 1);
                d = d.with_control(DialogControl::Choice {
                    id: "code".into(),
                    label: "Feature line:".into(),
                    options: features.iter().map(|(n, _)| n.clone()).collect(),
                    default_index: code,
                });
                let runs = &features[code].1;
                d = d.with_control(DialogControl::Choice {
                    id: "run".into(),
                    label: "Run:".into(),
                    options: runs.iter().enumerate().map(|(i, r)| run_label(i + 1, r)).collect(),
                    default_index: self.run.min(runs.len().saturating_sub(1)),
                });
            }
        }
        d.with_control(DialogControl::Text { id: "name".into(), label: "New alignment name:".into(), default: self.name.clone() })
            .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them. A changed corridor or code refreshes the
    /// dependent choices and asks for another OK.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // Keep the typed name before the early returns below: a changed
        // corridor or code reopens the dialog, which must still show it. A
        // blank name (a reopened OK may send the box empty) leaves the name
        // typed before it.
        if let Some(DialogValue::Text(t)) = values.get("name") {
            let typed = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if !typed.is_empty() {
                self.name = typed;
            }
        }
        let mut corridor = self.chosen;
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                corridor = *index;
            }
        }
        if corridor != self.chosen {
            self.chosen = corridor;
            self.features = corridor_features(&self.project, &self.corridors[self.chosen]);
            self.code = 0;
            self.shown_code = 0;
            self.run = 0;
            if let Err(e) = &self.features {
                return Err(e.clone());
            }
            return Err(format!("the codes and runs now show corridor '{}'; check them", self.corridors[self.chosen].name));
        }
        let features = self.features.as_ref().map_err(|e| e.clone())?;
        if features.is_empty() {
            return Err("the corridor has no feature lines".into());
        }
        let mut code = self.code.min(features.len() - 1);
        if let Some(DialogValue::Choice { index, .. }) = values.get("code") {
            if *index < features.len() {
                code = *index;
            }
        }
        if code != self.shown_code {
            self.shown_code = code;
            self.code = code;
            self.run = 0;
            return Err(format!("the runs now show feature line '{}'; check them", features[code].0));
        }
        self.code = code;
        let (code_name, runs) = &features[code];
        let mut run = self.run.min(runs.len() - 1);
        if let Some(DialogValue::Choice { index, .. }) = values.get("run") {
            if *index < runs.len() {
                run = *index;
            }
        }
        self.run = run;
        if let Some(e) = new_name_refusal(&self.project, &self.name) {
            return Err(e);
        }
        // The typed line carries spaces as `_`; check it reads back the
        // names and values meant.
        let corridor_name = &self.corridors[self.chosen].name;
        let corridor_token = carried_token(corridor_name).ok_or_else(|| format!("'{corridor_name}': the typed line can't carry this corridor's name (no = or #)"))?;
        let code_token = carried_token(code_name).ok_or_else(|| format!("'{code_name}': the typed line can't carry this code's name (no = or #)"))?;
        let name_token = carried_token(&self.name).ok_or_else(|| format!("'{}': the typed line can't carry this name (no = or #)", self.name))?;
        let line = format!("RD_ALIGNFROMCORR {corridor_token} CODE={code_token} RUN={} NAME={name_token}", run + 1);
        let read = from_corr_args(line.strip_prefix("RD_ALIGNFROMCORR ").unwrap_or(""))?;
        let corridor_names: Vec<&str> = self.corridors.iter().map(|c| c.name.as_str()).collect();
        if find_named(&corridor_names, &read.corridor) != Some(self.chosen) {
            return Err(format!("'{corridor_name}': the typed line would read another corridor."));
        }
        let codes: Vec<&str> = features.iter().map(|(n, _)| n.as_str()).collect();
        if read.code.as_deref().and_then(|c| find_named(&codes, c)) != Some(code) {
            return Err(format!("'{code_name}': the typed line would read another code."));
        }
        if read.run != Some(run + 1) {
            return Err("The typed line would read another run.".into());
        }
        // A name with a real `_` reads it as a space: refuse rather than
        // save another name.
        match &read.name {
            Some(n) if *n == self.name => {}
            _ => return Err(format!("'{}': the typed line reads '_' as a space; use a name without '_'", self.name)),
        }
        Ok(line)
    }
}

impl InteractiveCommand for AlignFromCorrDialog {
    /// Hunt (pattern 1): the feature lines and runs follow the corridor, and the runs the feature line, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["corridor", "code"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        // The suggested name follows the corridor too, until one is typed.
        let suggested = self.suggestion();
        let _ = self.take(&super::dialog_rules::event_values(&event));
        if self.name == suggested {
            self.name = self.suggestion();
        }
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNFROMCORR  {e}. Fix the values:"),
            None => "RD_ALIGNFROMCORR  Alignment from corridor:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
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
    use civil_engine::alignment::ElementData;
    use civil_engine::corridor::Region;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    /// A 200 m straight road north along e = 0 at grade 101, with corridor
    /// C on it (sections every 25 m, no target surface, so no daylights).
    fn road_project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let a = AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() };
        p.save_alignment(&a).unwrap();
        let prof = ProfileData { name: "FG".into(), alignment: "Main".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&prof).unwrap();
        crate::project::tests::save_road_copy(&p, "Road", 0.0);
        p.save_corridor(&CorridorData {
            name: "C".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 25.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        p
    }

    /// Like [`road_project`], but corridor C has two regions 50 m apart, so
    /// each feature line runs 0–50 and 100–150.
    fn gapped_project(tag: &str) -> Project {
        let p = road_project(tag);
        let mut c = p.corridors().into_iter().next().unwrap();
        c.regions = vec![
            Region { start: 0.0, end: 50.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
            Region { start: 100.0, end: 150.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
        ];
        p.save_corridor(&c).unwrap();
        p
    }

    fn args(corridor: &str, code: &str, run: Option<usize>, name: &str) -> FromCorrArgs {
        FromCorrArgs { corridor: corridor.into(), code: Some(code.into()), run, name: Some(name.into()) }
    }

    #[test]
    fn args_read_and_refuse() {
        let a = from_corr_args("C CODE=ETW_R RUN=2 NAME=Main_Road").unwrap();
        assert_eq!((a.corridor.as_str(), a.code.as_deref(), a.run, a.name.as_deref()), ("C", Some("ETW_R"), Some(2), Some("Main Road")));
        assert_eq!(from_corr_args("C").unwrap(), FromCorrArgs { corridor: "C".into(), ..Default::default() });
        for bad in ["C RUN=0", "C RUN=x", "C RUN=1.5", "C FOO=1", "C #1F"] {
            assert!(from_corr_args(bad).is_err(), "{bad}");
        }
        assert!(from_corr_args("C RUN=0").unwrap_err().contains("from 1"));
        assert!(from_corr_args("C #1F").unwrap_err().contains("no drawing pick"));
    }

    #[test]
    fn two_runs_need_run_and_are_listed() {
        let p = gapped_project("fromcorr-runs");
        let corridors = p.corridors();
        let mut host = TestHost::new();
        let e = run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", None, "Edge")).unwrap_err();
        assert!(e.contains("has 2 runs") && e.contains("RUN=1 (0+000.00 to 0+050.00, 50.00 m)") && e.contains("RUN=2 (0+100.00 to 0+150.00, 50.00 m)"), "{e}");
        assert!(host.undo.is_empty(), "nothing drawn");
        assert!(p.alignment("Edge").is_err(), "nothing saved");
        // RUN=9 is past the two runs.
        let e = run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", Some(9), "Edge")).unwrap_err();
        assert!(e.contains("RUN=9") && e.contains("(1 to 2)"), "{e}");
        // RUN=2 builds the second run: 100 to 150, so 0+000 to 0+050 shown.
        run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", Some(2), "Edge")).unwrap();
        let saved = p.alignment("Edge").unwrap();
        let a = Alignment::new(&saved).unwrap();
        assert!((a.sta_end() - 50.0).abs() < 1e-9, "{}", a.sta_end());
        let first = match &saved.coord_geom[0] {
            ElementData::Line(l) => l.start,
            _ => panic!("not a line"),
        };
        assert!(first.distance(Point::new(100.0, 3.5)) < 1e-9, "{first:?}");
    }

    #[test]
    fn an_unknown_code_lists_the_codes() {
        let p = road_project("fromcorr-code");
        let corridors = p.corridors();
        let mut host = TestHost::new();
        let e = run_align_from_corr(&mut host, &p, &corridors, &args("C", "Nope", None, "Edge")).unwrap_err();
        assert!(e.contains("has no feature line code 'Nope'") && e.contains("Origin") && e.contains("ETW_R"), "{e}");
        // A missing code says what can be given.
        let mut missing = args("C", "ETW_R", None, "Edge");
        missing.code = None;
        let e = run_align_from_corr(&mut host, &p, &corridors, &missing).unwrap_err();
        assert!(e.contains("CODE=<code> is needed") && e.contains("Origin"), "{e}");
        assert!(host.undo.is_empty() && p.alignment("Edge").is_err());
    }

    #[test]
    fn names_points_and_runs_are_refused() {
        let p = road_project("fromcorr-refusals");
        let corridors = p.corridors();
        let mut host = TestHost::new();
        // An existing alignment's name.
        let e = run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", None, "Main")).unwrap_err();
        assert!(e.contains("already exists"), "{e}");
        let e = run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", None, "")).unwrap_err();
        assert!(e.contains("needs a new alignment's name"), "{e}");
        // A run of fewer than 2 points, and two points in one place.
        let one = FeatureLineRun { stations: vec![0.0], points: vec![(Point::new(0.0, 0.0), 1.0)] };
        assert!(alignment_through(&one, "X").unwrap_err().contains("at least 2"));
        let same = FeatureLineRun {
            stations: vec![0.0, 25.0],
            points: vec![(Point::new(0.0, 0.0), 1.0), (Point::new(0.0, 0.0), 1.0)],
        };
        let e = alignment_through(&same, "X").unwrap_err();
        assert!(e.contains("same place") && e.contains("0+025.00") && e.contains("nothing saved"), "{e}");
        let nan = FeatureLineRun {
            stations: vec![0.0, 25.0],
            points: vec![(Point::new(0.0, 0.0), 1.0), (Point::new(f64::NAN, 5.0), 1.0)],
        };
        assert!(alignment_through(&nan, "X").unwrap_err().contains("not a finite number"));
        assert!(host.undo.is_empty(), "nothing drawn");
    }

    #[test]
    fn the_command_makes_an_all_line_alignment_and_draws_it_in_one_undo_group() {
        let p = road_project("fromcorr-command");
        let corridors = p.corridors();
        let mut host = TestHost::new();
        run_align_from_corr(&mut host, &p, &corridors, &args("C", "ETW_R", None, "Edge")).unwrap();
        assert_eq!(host.undo, ["New Alignment: From Corridor"], "one undo group");
        assert!(host.layers.iter().any(|l| l == draw::LAYER_ALIGN), "the alignment layer is made first: {:?}", host.layers);
        let saved = p.alignment("Edge").unwrap();
        assert_eq!(saved.name.as_deref(), Some("Edge"));
        // 9 stations (every 25 m over 200 m), so 8 straight lines, each a
        // step of 25 m north along e = 3.5 (the right edge).
        assert_eq!(saved.coord_geom.len(), 8);
        for (i, e) in saved.coord_geom.iter().enumerate() {
            let ElementData::Line(l) = e else { panic!("element {i} is not a line") };
            let n = i as f64 * 25.0;
            assert!((l.start.n - n).abs() < 1e-9 && (l.start.e - 3.5).abs() < 1e-9, "{i}: {:?}", l.start);
            assert!((l.end.n - (n + 25.0)).abs() < 1e-9 && (l.end.e - 3.5).abs() < 1e-9, "{i}: {:?}", l.end);
        }
        let a = Alignment::new(&saved).unwrap();
        assert!((a.sta_end() - 200.0).abs() < 1e-9);
        assert!(host.doc.entities().count() > 0, "the alignment is drawn");
    }

    fn submit(d: &mut AlignFromCorrDialog, corridor: usize, code: usize, run: usize, name: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("corridor".to_string(), DialogValue::Choice { index: corridor, text: String::new() }),
            ("code".to_string(), DialogValue::Choice { index: code, text: String::new() }),
            ("run".to_string(), DialogValue::Choice { index: run, text: String::new() }),
            ("name".to_string(), DialogValue::Text(name.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The name box's default in the open dialog.
    fn name_default(d: &AlignFromCorrDialog) -> String {
        d.modal_dialog()
            .unwrap()
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Text { id, default, .. } if id == "name" => Some(default.clone()),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn the_dialog_dispatches_the_typed_line() {
        let p = road_project("fromcorr-dialog");
        let mut d = AlignFromCorrDialog::from_project(&p, p.corridors());
        let def = d.modal_dialog().unwrap();
        let ids: Vec<String> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Choice { id, options, .. } => {
                assert!(!options.is_empty(), "{id} has no options");
                Some(id.clone())
            }
            DialogControl::Text { id, .. } => Some(id.clone()),
            _ => None,
        }).collect();
        assert_eq!(ids, ["corridor", "code", "run", "name"]);
        // The assembly's first code is Origin; the run labels carry the legs.
        let CommandStep::Dispatch(line) = submit(&mut d, 0, 0, 0, "Road Edge") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_ALIGNFROMCORR C CODE=Origin RUN=1 NAME=Road_Edge");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        // The typed line reads back the same values.
        let a = from_corr_args(line.strip_prefix("RD_ALIGNFROMCORR ").unwrap()).unwrap();
        assert_eq!((a.code.as_deref(), a.run, a.name.as_deref()), (Some("Origin"), Some(1), Some("Road Edge")));
        // Cancel changes nothing.
        let mut d = AlignFromCorrDialog::from_project(&p, p.corridors());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn the_dialog_refuses_a_blank_or_used_name_and_a_real_underscore() {
        let p = road_project("fromcorr-dialog-bad");
        let mut d = AlignFromCorrDialog::from_project(&p, p.corridors());
        assert!(matches!(submit(&mut d, 0, 0, 0, "  "), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("needs a new alignment's name"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "reopened");
        assert!(matches!(submit(&mut d, 0, 0, 0, "Main"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("already exists"), "{:?}", d.error);
        // `_` would be read as a space by the typed form, so the name would
        // not be the one typed.
        assert!(matches!(submit(&mut d, 0, 0, 0, "Road_Edge"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("reads '_' as a space"), "{:?}", d.error);
        assert!(matches!(submit(&mut d, 0, 0, 0, "Road Edge"), CommandStep::Dispatch(_)));
    }

    #[test]
    fn the_dialog_reopens_when_the_corridor_changes() {
        let p = road_project("fromcorr-dialog-switch");
        // A second corridor on the same alignment, so both build.
        let mut c2 = p.corridors().into_iter().next().unwrap();
        c2.name = "C2".into();
        c2.frequency = 50.0;
        p.save_corridor(&c2).unwrap();
        let mut d = AlignFromCorrDialog::from_project(&p, p.corridors());
        assert_eq!(d.corridors.len(), 2);
        assert!(matches!(submit(&mut d, 1, 0, 0, "Edge"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now show corridor 'C2'"), "{:?}", d.error);
        // The typed name is kept through the switch, so the reopened dialog
        // shows it again.
        assert_eq!(name_default(&d), "Edge");
        let def = d.modal_dialog().unwrap();
        // The code list is the new corridor's, and the next OK dispatches it.
        let codes = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "code" => Some((options.clone(), *default_index)),
            _ => None,
        });
        let (options, default) = codes.unwrap();
        assert!(options.contains(&"Origin".to_string()) && default == 0, "{options:?}");
        // A blank name on that next OK (the box shown as typed again) leaves
        // the name as it was.
        let CommandStep::Dispatch(line) = submit(&mut d, 1, 0, 0, "") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_ALIGNFROMCORR C2 CODE=Origin RUN=1 NAME=Edge");
    }

    #[test]
    fn the_dialog_reopens_when_the_code_changes_and_keeps_the_typed_name() {
        let p = road_project("fromcorr-dialog-code-switch");
        let mut d = AlignFromCorrDialog::from_project(&p, p.corridors());
        // The second code is ETW_L; choosing it asks for another OK with its
        // runs.
        assert!(matches!(submit(&mut d, 0, 1, 0, "Edge"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now show feature line 'ETW_L'"), "{:?}", d.error);
        assert_eq!(name_default(&d), "Edge");
        let CommandStep::Dispatch(line) = submit(&mut d, 0, 1, 0, "") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_ALIGNFROMCORR C CODE=ETW_L RUN=1 NAME=Edge");
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// [`run_align_from_corr`] and the alignment drawing.
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new() }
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
            crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
        }
        fn add_layer(&mut self, config: LayerConfig) -> Option<Handle> {
            self.layers.push(config.name);
            None
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
        }
        fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
            crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
        }
        fn push_undo(&mut self, label: &str) {
            self.undo.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, _msg: &str) {}
        fn push_output(&mut self, _msg: &str) {}
        fn push_error(&mut self, _msg: &str) {}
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
}
