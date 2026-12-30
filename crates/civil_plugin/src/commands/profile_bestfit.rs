// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_PROFBESTFIT`: a new profile fitted with straight lines through a
//! stored profile's points (WP3; Civil 3D's Best Fit Profile, lines only).

use super::*;
use civil_engine::profile::{Profile, ProfileData, Source};
use civil_engine::profile_best_fit as best_fit;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_PROFBESTFIT`'s arguments as the typed form reads them.
#[derive(Debug, Clone, PartialEq)]
struct BestFitArgs {
    /// The positional alignment name, as typed.
    align: String,
    /// `FROM=`: the stored profile to fit, as typed.
    from: String,
    /// The new profile's name, spaces read from `_`.
    name: String,
    /// Largest vertical distance from a fitted line, in metres.
    tol: f64,
    /// Curve length for the interior PVIs; `None` leaves them as angle points.
    curve: Option<f64>,
}

fn parse_positive(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| format!("{what}={text}: needs a number above 0"))
}

/// `args` as `RD_PROFBESTFIT` reads them. Shared with
/// [`BestFitProfileDialog`], so its line reads as the typed form does.
fn profile_best_fit_args(args: &str) -> Result<BestFitArgs, String> {
    let (opts, hex, align) = split_args(args);
    if hex.is_some() {
        return Err("RD_PROFBESTFIT takes names, not a pick: RD_PROFBESTFIT <alignment> FROM=<stored profile> NAME=<new>".into());
    }
    if align.is_empty() {
        return Err("Name the alignment: RD_PROFBESTFIT <alignment> FROM=<stored profile> NAME=<new> [TOL=0.5] [L=<curve length>]".into());
    }
    for (k, _) in &opts {
        if !["FROM", "NAME", "TOL", "L"].contains(&k.as_str()) {
            return Err(format!("Unknown option '{k}' (FROM, NAME, TOL, L)"));
        }
    }
    let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    let from = get("FROM").ok_or("Give FROM=<stored profile> (RD_PROFILELIST lists them)")?;
    let name = match get("NAME") {
        Some(n) => n.replace('_', " ").trim().to_owned(),
        None => return Err("Give the new profile's name: NAME=<new> (spaces as _)".into()),
    };
    if name.is_empty() {
        return Err("NAME= needs the new profile's name".into());
    }
    let tol = match get("TOL") {
        Some(t) => parse_positive(&t, "TOL")?,
        None => best_fit::DEFAULT_TOL,
    };
    let curve = match get("L") {
        Some(l) => Some(parse_positive(&l, "L")?),
        None => None,
    };
    Ok(BestFitArgs { align, from, name, tol, curve })
}

/// What [`plan_fit`] worked out, before anything is saved.
#[derive(Debug)]
struct PlannedFit {
    /// The stored alignment's own name.
    align_name: String,
    /// The stored source profile's own name.
    source: String,
    /// Points fitted.
    points: usize,
    /// The fitted lines, for the report.
    lines: Vec<best_fit::FitLine>,
    /// Each line's points measured against the built profile: what the
    /// report shows.
    deviations: Vec<best_fit::ProfileDeviation>,
    /// The new profile, ready to save.
    profile: ProfileData,
}

/// Resolve the alignment and source profile, fit, check the new profile
/// builds, and measure the fitted lines against it. Nothing is saved; the
/// dialog runs this too, so a line it dispatches can't be refused later.
fn plan_fit(p: &Project, a: &BestFitArgs) -> Result<PlannedFit, String> {
    let data = p.alignment(&a.align)?;
    let align_name = data.name.clone().unwrap_or_else(|| a.align.clone());
    let src = find_profile(p, &a.from, Some(&align_name))?;
    if p.profiles(&align_name).iter().any(|q| q.name.eq_ignore_ascii_case(&a.name)) {
        return Err(format!("'{align_name}' already has a profile named '{}': give another NAME=.", a.name));
    }
    let points: Vec<(f64, f64)> = src.pvis.iter().map(|q| (q.station, q.elevation)).collect();
    let lines = best_fit::fit(&points, a.tol).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
    let pvis = best_fit::pvis(&lines, a.curve).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
    let alignment = Alignment::new(&data).map_err(|e| e.to_string())?;
    let built = Profile::build(&pvis).map_err(|e| format!("{}. Use a smaller L=, or leave it out.", e.message(&shown(&alignment))))?;
    // Where a neighbouring line crosses a run inside it, the saved profile
    // follows the neighbour, so report the points against the built profile.
    let deviations = best_fit::profile_deviations(&points, &lines, &built);
    let profile = ProfileData {
        name: a.name.clone(),
        alignment: align_name.clone(),
        desc: Some(format!("Best fit through {} of '{}', TOL={} m", plural(points.len(), "point"), src.name, a.tol)),
        source: Source::Layout,
        pvis,
        gaps: Vec::new(),
        offset_of: None,
        superimposed_of: None,
    };
    Ok(PlannedFit { align_name, source: src.name, points: points.len(), lines, deviations, profile })
}

/// The report for a planned fit: each line's point count, grade and its
/// points' largest and RMS deviation from the saved profile, then one
/// warning for every line whose points are over `tol` from it (saved
/// anyway: real noisy data rarely crosses).
fn fit_report(lines: &[best_fit::FitLine], deviations: &[best_fit::ProfileDeviation], tol: f64) -> Vec<String> {
    let mut out = Vec::with_capacity(deviations.len());
    for (l, d) in lines.iter().zip(deviations) {
        out.push(format!(
            "  line {}: {}, grade {:+.2} %, max vertical deviation {:.3} m, RMS {:.3} m.",
            d.line,
            plural(l.points, "point"),
            l.grade * 100.0,
            d.max_dev,
            d.rms_dev
        ));
        if d.max_dev > tol {
            out.push(format!(
                "  warning: line {}'s points are up to {:.3} m from the saved profile, over TOL={tol} m; saved anyway.",
                d.line, d.max_dev
            ));
        }
    }
    out
}

/// `RD_PROFBESTFIT <alignment> FROM=<stored profile> NAME=<new> [TOL=0.5]
/// [L=<curve length>]`: a new design profile fitted with straight lines
/// through another profile's points, in station order. The fit is vertical
/// (stations only rise): each greedy run stays within `TOL` of its
/// least-squares line. Neighbouring lines meet at PVIs; `L` curves every
/// interior PVI. Each line's largest and RMS deviation from the saved
/// profile (curves included) is reported; a line over `TOL` from it adds a
/// warning but the profile is saved anyway. The source must be a stored
/// profile of the alignment, and the name new. Saved and the views redrawn
/// in one undo step. Bare, it opens [`BestFitProfileDialog`].
pub fn profile_best_fit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = BestFitProfileDialog::from_project(project::current(host)?)?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let a = profile_best_fit_args(args)?;
        let p = project::current(host)?;
        let plan = plan_fit(&p, &a)?;
        let alignment = load(host, &plan.align_name)?;
        save_profile_and_refresh(host, &p, &alignment, &plan.profile, "RD_PROFBESTFIT")?;
        for line in fit_report(&plan.lines, &plan.deviations, a.tol) {
            host.push_output(&line);
        }
        let pvis = &plan.profile.pvis;
        let curves = pvis.iter().filter(|q| q.curve.is_some()).count();
        let tol = if a.curve.is_some() { format!("TOL={} m", a.tol) } else { format!("TOL={} m, no curves", a.tol) };
        host.push_info(&format!(
            "Civil-OCS: best-fit profile '{}' on '{}' from '{}': {} fitted with {} ({tol}), {}{} from {} to {}.",
            plan.profile.name,
            plan.align_name,
            plan.source,
            plural(plan.points, "point"),
            plural(plan.lines.len(), "line"),
            plural(pvis.len(), "PVI"),
            if curves > 0 { format!(" and {curves_curve} of {:.3} m", a.curve.unwrap_or_default(), curves_curve = plural(curves, "curve")) } else { String::new() },
            draw::format_station(alignment.internal_to_station(pvis[0].station), 2),
            draw::format_station(alignment.internal_to_station(pvis[pvis.len() - 1].station), 2)
        ));
        Ok(())
    });
}

/// `<align> - FG 1`, `- FG 2`, …: the first design profile name not used
/// on `align` ([`civil_engine::names::default_name`]).
fn next_name(p: &Project, align: &str) -> String {
    let used: Vec<String> = p.profiles(align).into_iter().map(|f| f.name).collect();
    civil_engine::names::default_name(align, civil_engine::names::DESIGN_PROFILE, &used)
}

/// The bare `RD_PROFBESTFIT` dialog: a Choice of stored profile (labelled
/// with its alignment), the new name, TOL and the curve length L. OK
/// dispatches the typed line, checked with [`plan_fit`] so a refusal reopens
/// it with the values kept; the typed line would otherwise refuse it after
/// the dialog closed.
struct BestFitProfileDialog {
    project: Project,
    /// Every stored profile: (profile, alignment).
    profiles: Vec<(String, String)>,
    pick: usize,
    name: String,
    /// The NAME last suggested: a NAME left at it follows a change of
    /// profile, an edited one stays.
    suggested: String,
    tol: String,
    l: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl BestFitProfileDialog {
    fn from_project(project: Project) -> Result<Self, String> {
        let profiles: Vec<(String, String)> = project
            .alignments()
            .into_iter()
            .filter_map(|a| a.name)
            .flat_map(|a| project.profiles(&a).into_iter().map(move |f| (f.name, a.clone())))
            .collect();
        let Some((_, align)) = profiles.first() else {
            return Err("The project has no profiles to fit (make one with RD_PROFILESURF or RD_PVI).".into());
        };
        let name = next_name(&project, align);
        Ok(Self {
            project,
            profiles,
            pick: 0,
            name: name.clone(),
            suggested: name,
            tol: format!("{}", best_fit::DEFAULT_TOL),
            l: String::new(),
            error: None,
            closed: false,
        })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Best Fit Profile").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let labels = self.profiles.iter().map(|(n, a)| format!("{n} ({a})")).collect();
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        d.with_control(DialogControl::InfoText {
            text: "Straight lines fitted through the stored profile's points, in station order. Stations only rise, so each \
                   run stays within TOL vertically of its least-squares line; neighbouring lines meet at PVIs, and L curves \
                   each interior PVI. Each line's largest and RMS deviation from the saved profile (curves included) is \
                   reported; a line over TOL from it adds a warning, but the profile is saved anyway."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "profile".into(), label: "Fit through:".into(), options: labels, default_index: self.pick })
        .with_control(text("name", "New profile name:", &self.name))
        .with_control(text("tol", "Tolerance TOL (m):", &self.tol))
        .with_control(text("l", "Curve length L (m) on interior PVIs, blank for none:", &self.l))
        .submit_label("Create")
    }

    /// Keep the submitted values, then the typed line for them, checked as
    /// the command will check it.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.pick = *index;
            }
        }
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        (self.name, self.tol, self.l) = (text("name"), text("tol"), text("l"));
        let (src, align) = self.profiles[self.pick].clone();
        // A NAME left at the suggestion made for another profile follows
        // the change: refill it and let the user check it.
        let fresh = next_name(&self.project, &align);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("The name now suggests '{}' for '{src}' on '{align}'; check it", self.name));
        }
        if self.name.is_empty() {
            return Err("give the new profile a name".into());
        }
        let name_token = carried_token(&self.name).filter(|t| t.replace('_', " ") == self.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this name (single spaces between words; no =, # or _)", self.name)
        })?;
        let (Some(align_token), Some(src_token)) = (carried_token(&align), carried_token(&src)) else {
            return Err(format!("the typed line can't carry '{align}' or '{src}' (single spaces between words; no = or #); rename it first"));
        };
        let tol = parse_positive(&self.tol, "TOL")?;
        let curve = if self.l.is_empty() { None } else { Some(parse_positive(&self.l, "L")?) };
        let mut words = vec![
            "RD_PROFBESTFIT".to_owned(),
            align_token,
            format!("FROM={src_token}"),
            format!("NAME={name_token}"),
            format!("TOL={}", self.tol),
        ];
        if !self.l.is_empty() {
            words.push(format!("L={}", self.l));
        }
        let line = line(&words.iter().map(String::as_str).collect::<Vec<_>>());
        let read = profile_best_fit_args(line.strip_prefix("RD_PROFBESTFIT ").unwrap_or_default())?;
        if read.name != self.name || read.tol != tol || read.curve != curve {
            return Err("The typed line would read the values differently.".into());
        }
        // The source profile and alignment must come back as chosen, and
        // the fit must pass every check the command makes.
        let plan = plan_fit(&self.project, &read)?;
        if plan.align_name != align || plan.source != src {
            return Err(format!("the line would read another profile than '{src}' on '{align}'; rename it first"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for BestFitProfileDialog {
    /// Hunt (pattern 1): the suggested name follows the profile, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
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
            Some(e) => format!("RD_PROFBESTFIT  {e}. Fix the values:"),
            None => "RD_PROFBESTFIT  Best-fit profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

    #[test]
    fn a_name_of_only_underscores_is_refused() {
        let e = profile_best_fit_args("A FROM=P NAME=__").unwrap_err();
        assert!(e.contains("NAME="), "{e}");
    }
    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::Pvi;
    use civil_engine::Point;

    fn temp(tag: &str) -> Project {
        crate::project::tests::temp_project(tag)
    }

    /// An alignment `A` from station 0 to 400 along easting, and a stored
    /// profile `EG` on it with the six points the engine tests fit.
    fn fitted(tag: &str) -> Project {
        stored(tag, &[(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 101.0), (40.0, 102.0), (50.0, 103.0)])
    }

    /// An alignment `A` from station 0 to 400 along easting, and a stored
    /// profile `EG` on it through `points`.
    fn stored(tag: &str, points: &[(f64, f64)]) -> Project {
        let p = temp(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let pvis = points.iter().map(|&(s, z)| Pvi::new(s, z)).collect();
        let pr = ProfileData { name: "EG".into(), alignment: "A".into(), source: Source::Layout, pvis, ..Default::default() };
        p.save_profile(&pr).unwrap();
        p
    }

    fn args(text: &str) -> BestFitArgs {
        profile_best_fit_args(text).unwrap()
    }

    #[test]
    fn the_typed_form_reads_what_the_help_says() {
        assert_eq!(
            args("A FROM=EG NAME=Best_Fit"),
            BestFitArgs { align: "A".into(), from: "EG".into(), name: "Best Fit".into(), tol: 0.5, curve: None }
        );
        assert_eq!(args("Main Road FROM=EG_Line NAME=Fit TOL=0.25 L=20").name, "Fit");
        // The alignment stays as typed; Project::alignment reads `_` as a space.
        assert_eq!(args("Main_Road FROM=EG NAME=Fit").align, "Main_Road");
        assert_eq!(args("A FROM=EG NAME=Fit TOL=0.25 L=20").curve, Some(20.0));
        // Refusals: a missing name, a bad number, an unknown option, a pick.
        for (text, want) in [
            ("A NAME=Fit", "FROM="),
            ("A FROM=EG", "NAME="),
            ("A FROM=EG NAME=Fit TOL=0", "TOL"),
            ("A FROM=EG NAME=Fit L=-2", "L"),
            ("A FROM=EG NAME=Fit R=5", "Unknown option"),
            ("A FROM=EG NAME=Fit #2A", "not a pick"),
            ("", "Name the alignment"),
        ] {
            let e = profile_best_fit_args(text).unwrap_err();
            assert!(e.contains(want), "{text}: {e}");
        }
    }

    #[test]
    fn a_fit_is_planned_before_anything_is_saved() {
        let p = fitted("profbffit");
        let plan = plan_fit(&p, &args("A FROM=EG NAME=Fit TOL=0.2")).unwrap();
        assert_eq!((plan.align_name.as_str(), plan.source.as_str(), plan.points), ("A", "EG", 6));
        assert_eq!(plan.lines.len(), 2);
        let pvis = &plan.profile.pvis;
        assert_eq!(pvis.len(), 3);
        assert_eq!((pvis[0].station, pvis[0].elevation), (0.0, 100.0));
        assert!((pvis[1].station - 20.0).abs() < 1e-9 && (pvis[1].elevation - 100.0).abs() < 1e-9);
        assert_eq!((pvis[2].station, pvis[2].elevation), (50.0, 103.0));
        assert!(pvis.iter().all(|q| q.curve.is_none()));
        assert_eq!(plan.profile.source, Source::Layout);
        assert!(plan.profile.desc.as_deref().unwrap().contains("TOL=0.2 m"));
        // Nothing was written.
        assert!(p.profiles("A").iter().all(|q| q.name != "Fit"));
    }

    #[test]
    fn a_crossing_inside_a_run_is_reported_against_the_saved_profile() {
        // TOL=0.2: a flat run at 100 to station 20, then (30, 99) rising at
        // 10 %. The lines cross at station 40, inside the second run, so
        // the saved profile is flat at 100 up to 40 and the point at 30 is
        // 1 m below it. The fit is saved anyway, with a warning.
        let p = stored("probfcross", &[(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 99.0), (40.0, 100.0), (50.0, 101.0)]);
        let plan = plan_fit(&p, &args("A FROM=EG NAME=Fit TOL=0.2")).unwrap();
        assert_eq!(plan.lines.len(), 2);
        assert_eq!((plan.deviations[0].line, plan.deviations[0].max_dev), (1, 0.0));
        assert_eq!(plan.deviations[1].line, 2);
        assert!((plan.deviations[1].max_dev - 1.0).abs() < 1e-9, "{}", plan.deviations[1].max_dev);
        assert!((plan.profile.pvis[1].station - 40.0).abs() < 1e-9, "{}", plan.profile.pvis[1].station);
        let report = fit_report(&plan.lines, &plan.deviations, 0.2);
        assert_eq!(report.len(), 3, "{report:?}");
        assert!(report[1].contains("line 2:") && report[1].contains("1.000 m"), "{report:?}");
        assert!(report[2].contains("warning: line 2's points") && report[2].contains("1.000 m"), "{report:?}");
    }

    #[test]
    fn l_curves_the_interior_pvis_and_must_fit() {
        let p = fitted("profbfl");
        let plan = plan_fit(&p, &args("A FROM=EG NAME=Fit TOL=0.2 L=15")).unwrap();
        assert!(plan.profile.pvis[0].curve.is_none());
        assert_eq!(plan.profile.pvis[1].curve, Some(civil_engine::profile::VCurve::Parabola { length: Some(15.0), k: None }));
        assert!(plan.profile.pvis[2].curve.is_none());
        // 20 m to the PVI on one side and 30 on the other: 80 m overlaps it.
        let e = plan_fit(&p, &args("A FROM=EG NAME=Fit TOL=0.2 L=80")).unwrap_err();
        assert!(e.contains("overlaps"), "{e}");
    }

    #[test]
    fn a_taken_name_and_a_bad_source_are_refused() {
        let p = fitted("profbft");
        let e = plan_fit(&p, &args("A FROM=EG NAME=EG")).unwrap_err();
        assert!(e.contains("already has a profile named 'EG'"), "{e}");
        let e = plan_fit(&p, &args("A FROM=Nope NAME=Fit")).unwrap_err();
        assert!(e.contains("No profile named 'Nope'"), "{e}");
        let e = plan_fit(&p, &args("B FROM=EG NAME=Fit")).unwrap_err();
        assert!(e.contains("No alignment named 'B'"), "{e}");
    }

    #[test]
    fn the_dialog_dispatches_a_line_that_will_not_be_refused() {
        let p = fitted("probfd");
        let mut d = BestFitProfileDialog::from_project(p).unwrap();
        assert_eq!(d.name, "A - FG 1");
        let mut values = std::collections::HashMap::new();
        values.insert("name".to_owned(), DialogValue::Text("Fit".into()));
        values.insert("tol".to_owned(), DialogValue::Text("0.2".into()));
        values.insert("l".to_owned(), DialogValue::Text("15".into()));
        values.insert("profile".to_owned(), DialogValue::Choice { index: 0, text: String::new() });
        let line = d.take(&values).unwrap();
        assert_eq!(line, "RD_PROFBESTFIT A FROM=EG NAME=Fit TOL=0.2 L=15");
        // A taken name reopens with the message instead of dispatching.
        values.insert("name".to_owned(), DialogValue::Text("EG".into()));
        let e = d.take(&values).unwrap_err();
        assert!(e.contains("already has a profile named 'EG'"), "{e}");
    }
}
