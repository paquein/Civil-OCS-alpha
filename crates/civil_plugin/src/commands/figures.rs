//! `RD_FIGURES`: Civil 3D's field-to-finish linework (WC10). Survey figures
//! from point descriptions: the first word is the figure code, and the
//! second `BEG`, `END` or `CLS` starts, ends or closes a figure of it.

use super::*;
use civil_engine::figures::{self as fig, CodeSet, Figures};
use civil_engine::points::{describe_numbers, PointStore};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_FIGURES`' arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct FiguresArgs {
    /// The point group's name (`None`: every point, as `GROUP=*`).
    group: Option<String>,
    /// The figure codes to keep, in the order typed.
    codes: Option<Vec<String>>,
}

/// `args` as `RD_FIGURES` reads them. Shared with [`FiguresDialog`], so its
/// line reads as the typed form does.
fn figures_args(args: &str) -> Result<FiguresArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("This command takes no drawing pick; give GROUP= or CODE=.".into());
    }
    if !rest.is_empty() {
        return Err(format!("'{rest}': give GROUP= or CODE= for the figures to draw"));
    }
    let mut out = FiguresArgs::default();
    for (k, v) in &opts {
        match k.as_str() {
            "GROUP" => {
                let g = v.trim();
                if g.is_empty() {
                    return Err("GROUP=: name a point group".into());
                }
                out.group = Some(g.to_owned());
            }
            "CODE" => {
                let mut codes = Vec::new();
                for c in v.split(',').map(str::trim) {
                    if c.is_empty() {
                        return Err(format!("CODE={v}: give one or more codes, comma separated"));
                    }
                    if !codes.iter().any(|x: &String| x.eq_ignore_ascii_case(c)) {
                        codes.push(c.to_owned());
                    }
                }
                out.codes = Some(codes);
            }
            _ => return Err(format!("Unknown option '{k}' (GROUP, CODE)")),
        }
    }
    Ok(out)
}

/// `EP at point 3; FL at point 7` for the refusal and the report.
fn short_list(short: &[fig::ShortFigure]) -> String {
    short.iter().map(|s| format!("{} at point {}", s.code, describe_numbers(&s.numbers))).collect::<Vec<_>>().join("; ")
}

/// The figures `a` names among `store`'s points, or why there are none.
/// Shared with [`FiguresDialog`], so the dialog refuses what the typed form
/// would.
fn figures_for(store: &PointStore, a: &FiguresArgs, set: &CodeSet) -> Result<Figures, String> {
    let pts = store.select(a.group.as_deref()).map_err(|e| {
        let groups: Vec<&str> = store.groups.iter().map(|g| g.name.as_str()).collect();
        if groups.is_empty() {
            e.to_string()
        } else {
            format!("{e} (groups: {})", groups.join(", "))
        }
    })?;
    if pts.is_empty() {
        return Err(match a.group.as_deref() {
            Some(g) => format!("Point group '{g}' has no points."),
            None => "The project has no points.".into(),
        });
    }
    let r = fig::build(&pts, a.codes.as_deref(), set).map_err(|e| e.to_string())?;
    if r.figures.is_empty() {
        return Err(format!("No figure has at least 2 points, so nothing is drawn: {}.", short_list(&r.short)));
    }
    Ok(r)
}

/// `RD_FIGURES [GROUP=<point group>] [CODE=<code>[,…]]`: **survey figures**
/// (Civil 3D's field-to-finish linework) from the points' descriptions. A
/// point's first word is its figure code; points of one code join in
/// point-number order into a 3D polyline. A second word `BEG` starts a new
/// figure of the code, `END` ends the open one and `CLS` ends it closed;
/// any other second word is a note. Points of different codes don't join
/// each other. A figure under 2 points is reported, not drawn. `GROUP=`
/// keeps one point group's points (`GROUP=*` is every point) and `CODE=`
/// some codes; an unknown code is refused with the codes the points have.
/// Every figure is drawn on `C-SURV-FIG` in one undo group, replacing the
/// figures drawn before. Nothing is saved in the project. There is no
/// code-set file yet, so only `BEG`, `END` and `CLS` are read.
pub fn figures(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let store = p.points()?;
        if store.points.is_empty() {
            return Err(format!("Project '{}' has no points. Import some with RD_POINTIMPORT.", p.name));
        }
        if args.trim().is_empty() {
            let (set, _) = p.figure_code_set()?;
            host.start_interactive(crate::commands::polished(Box::new(FiguresDialog::new(store).with_code_set(set))));
            return Ok(());
        }
        let a = figures_args(args)?;
        run_figures(host, &p, a)
    });
}

/// [`figures`]'s body with arguments: erase the figures drawn before, draw
/// these in one undo group and report them.
fn run_figures(host: &mut dyn HostApi, p: &Project, a: FiguresArgs) -> Result<(), String> {
    let store = p.points()?;
    let (set, bad) = p.figure_code_set()?;
    let r = figures_for(&store, &a, &set)?;
    host.push_undo(&undo_cmd("RD_FIGURES"));
    draw::ensure_layers(host);
    let tag = Tag::figures();
    draw::erase_tagged(host, &[crate::figures::LAYER_FIGURE], &tag);
    let n = draw::add_tagged(host, crate::figures::figure_entities(&r.figures), &tag);
    host.bump_geometry();
    host.set_dirty();
    for (i, f) in r.figures.iter().enumerate() {
        // A point with no elevation sits at z=0, which bends the 3D length:
        // name those points and mark it unreliable.
        let missing = f.points_without_elevation();
        let length3d = if missing.is_empty() {
            format!("{:.2} m 3D", f.length3d())
        } else {
            let points = if missing.len() == 1 { "point" } else { "points" };
            format!("{:.2} m 3D, unreliable: no elevation at {points} {}", f.length3d(), describe_numbers(&missing))
        };
        host.push_info(&format!(
            "Civil-OCS: figure {}: {}{} — {}, {:.2} m plan ({length3d}).",
            i + 1,
            f.code,
            if f.closed { " (closed)" } else { "" },
            plural(f.points.len(), "point"),
            f.plan_length(),
        ));
    }
    if !r.short.is_empty() {
        host.push_output(&format!("  No figure (under 2 points): {}.", short_list(&r.short)));
    }
    for line in &bad {
        host.push_output(&format!("  Code set ignored {line}"));
    }
    for note in &r.notes {
        host.push_output(&format!("  {note}."));
    }
    let points: usize = r.figures.iter().map(|f| f.points.len()).sum();
    let plan: f64 = r.figures.iter().map(|f| f.plan_length()).sum();
    host.push_info(&format!(
        "Civil-OCS: {} from {}, {:.2} m plan; {n_entities} on {}.",
        plural(r.figures.len(), "figure"),
        plural(points, "point"),
        plan,
        crate::figures::LAYER_FIGURE, n_entities = plural(n, "entity")
    ));
    Ok(())
}

/// The bare `RD_FIGURES` dialog: the points (all or a group) and the codes.
/// OK checks them as the typed form does and dispatches it; it takes no
/// drawing pick. A refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct FiguresDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: PointStore,
    /// The chosen point group, or `None` for every point.
    group: Option<usize>,
    /// The codes box as typed (comma separated; blank: every code).
    codes: String,
    error: Option<String>,
    /// The project's code set: what OK checks the figures with.
    codeset: CodeSet,
    /// OK or Cancel was given (see [`FiguresDialog`]).
    closed: bool,
}

impl FiguresDialog {
    fn new(store: PointStore) -> Self {
        Self { store, group: None, codes: String::new(), error: None, codeset: CodeSet::default(), closed: false }
    }

    fn with_code_set(mut self, codeset: CodeSet) -> Self {
        self.codeset = codeset;
        self
    }

    /// The groups the choice offers, in store order. The built-in All
    /// Points group is left out: the choice's own **All points** is it.
    fn shown_groups(&self) -> Vec<usize> {
        (0..self.store.groups.len()).filter(|&i| !self.store.groups[i].is_all_points()).collect()
    }

    /// **All points**, then the groups.
    fn options(&self) -> Vec<String> {
        std::iter::once("All points".to_owned())
            .chain(self.shown_groups().into_iter().map(|i| self.store.groups[i].name.clone()))
            .collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Survey Figures").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d = d
            .with_control(DialogControl::InfoText {
                text: "Field-to-finish linework from the points' descriptions: the first word is the figure code, and \
                       the second BEG starts a new figure of that code, END ends it and CLS closes it. Each figure is a \
                       3D polyline on C-SURV-FIG; drawing again replaces the figures drawn before. There is no code-set \
                       file, so only BEG, END and CLS are read."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::Choice {
                id: "points".into(),
                label: "Points:".into(),
                options: self.options(),
                default_index: self
                    .group
                    .and_then(|g| self.shown_groups().iter().position(|&i| i == g))
                    .map_or(0, |k| k + 1),
            })
            .with_control(DialogControl::Text {
                id: "codes".into(),
                label: "Figure codes (comma separated; blank: all):".into(),
                default: self.codes.clone(),
            });
        d.submit_label("Draw")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("points") {
            self.group = index.checked_sub(1).and_then(|k| self.shown_groups().get(k).copied());
        }
        if let Some(DialogValue::Text(t)) = values.get("codes") {
            self.codes = t.trim().to_owned();
        }
        let mut line = "RD_FIGURES".to_string();
        let group_name = match self.group {
            Some(i) => {
                let name = self.store.groups[i].name.clone();
                let token = carried_token(&name).ok_or_else(|| {
                    format!("'{name}': the typed line can't carry this group's name in GROUP= (single spaces between words; no = or #)")
                })?;
                line += &format!(" GROUP={token}");
                Some(name)
            }
            None => None,
        };
        let mut codes: Vec<String> = Vec::new();
        if !self.codes.is_empty() {
            for c in self.codes.split(',') {
                let c = c.trim();
                if c.is_empty() {
                    return Err(format!("CODE={}: give one or more codes, comma separated", self.codes));
                }
                if c.split_whitespace().count() != 1 {
                    return Err(format!("'{c}': a figure code is one word, so it can't hold a space"));
                }
                if !codes.iter().any(|x| x.eq_ignore_ascii_case(c)) {
                    codes.push(c.to_owned());
                }
            }
            line += &format!(" CODE={}", codes.join(","));
        }
        // All points and every code would be the bare line, which opens this
        // dialog again: name the all-points group as the typed form does.
        if group_name.is_none() && codes.is_empty() {
            line += " GROUP=*";
        }
        // The typed line reads the values meant, and the typed form's own
        // checks pass on it.
        let read = figures_args(line.strip_prefix("RD_FIGURES").unwrap_or(""))?;
        if read.group.as_deref().and_then(|g| self.store.group(g)).map(|g| g.name.clone()) != group_name {
            return Err("The typed line would read another point group.".into());
        }
        if read.codes.as_deref() != (!codes.is_empty()).then_some(codes.as_slice()) {
            return Err("The typed line would read the codes differently.".into());
        }
        figures_for(&self.store, &FiguresArgs { group: group_name, codes: (!codes.is_empty()).then_some(codes) }, &self.codeset)?;
        Ok(line)
    }
}

impl InteractiveCommand for FiguresDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_FIGURES  {e}. Fix the values:"),
            None => "RD_FIGURES  Survey figures:".into(),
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
    use civil_engine::points::{CogoPoint, PointGroup};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    fn pt(number: u32, n: f64, e: f64, z: Option<f64>, desc: &str) -> CogoPoint {
        CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None }
    }

    /// A temp project with points 1 EP, 2 EP, 3 FL and 4 FL, plus the group
    /// Edge (1 and 2) and the empty group Empty.
    fn edge_project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let mut store = PointStore {
            points: vec![
                pt(1, 0.0, 0.0, Some(100.0), "EP BEG"),
                pt(2, 10.0, 0.0, Some(101.0), "EP"),
                pt(3, 20.0, 0.0, None, "FL"),
                pt(4, 20.0, 10.0, None, "FL CLS"),
            ],
            ..Default::default()
        };
        store.ensure_all_points();
        store.push_group(PointGroup { name: "Edge".into(), points: vec![1, 2], ..Default::default() });
        store.push_group(PointGroup { name: "Empty".into(), ..Default::default() });
        p.save_points(&store).unwrap();
        p
    }

    fn args(group: Option<&str>, codes: Option<&[&str]>) -> FiguresArgs {
        FiguresArgs {
            group: group.map(str::to_owned),
            codes: codes.map(|c| c.iter().map(|s| s.to_string()).collect()),
        }
    }

    #[test]
    fn args_read_and_refuse() {
        assert_eq!(figures_args("").unwrap(), FiguresArgs::default());
        let a = figures_args("GROUP=Edge CODE=EP,fl").unwrap();
        assert_eq!((a.group.as_deref(), a.codes.as_deref()), (Some("Edge"), Some(&["EP".to_string(), "fl".to_string()][..])));
        // Repeated codes in other cases fold into one.
        assert_eq!(figures_args("CODE=EP,ep,FL").unwrap().codes, Some(vec!["EP".into(), "FL".into()]));
        for bad in ["EP", "GROUP=", "CODE=", "CODE=EP,,FL", "FOO=1", "#1F"] {
            assert!(figures_args(bad).is_err(), "{bad}");
        }
        assert!(figures_args("EP").unwrap_err().contains("GROUP= or CODE="));
        assert!(figures_args("#1F").unwrap_err().contains("no drawing pick"));
        assert!(figures_args("CODE=").unwrap_err().contains("one or more codes"));
    }

    #[test]
    fn the_dialog_dispatches_the_typed_line() {
        let p = edge_project("figures-dialog");
        let store = p.points().unwrap();
        let mut d = FiguresDialog::new(store);
        let def = d.modal_dialog().unwrap();
        let choice = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "points" => Some((options.clone(), *default_index)),
            _ => None,
        });
        let (options, default) = choice.unwrap();
        assert_eq!(options, ["All points", "Edge", "Empty"]);
        assert_eq!(default, 0);
        let CommandStep::Dispatch(line) = submit(&mut d, 0, "EP") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_FIGURES CODE=EP");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        // The typed line reads back the same values.
        let a = figures_args(line.strip_prefix("RD_FIGURES").unwrap()).unwrap();
        assert_eq!(a.codes, Some(vec!["EP".to_string()]));
        // A group, and codes with spaces beside the commas.
        let mut d = FiguresDialog::new(p.points().unwrap());
        let CommandStep::Dispatch(line) = submit(&mut d, 1, " EP ") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_FIGURES GROUP=Edge CODE=EP");
        assert_eq!(figures_args("GROUP=Edge CODE=EP").unwrap().group.as_deref(), Some("Edge"));
        let mut d = FiguresDialog::new(p.points().unwrap());
        let CommandStep::Dispatch(line) = submit(&mut d, 0, " EP , FL ") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_FIGURES CODE=EP,FL");
        // A blank codes box draws every code. The all-points group is named,
        // so the line isn't bare and doesn't reopen the dialog.
        let mut d = FiguresDialog::new(p.points().unwrap());
        let CommandStep::Dispatch(line) = submit(&mut d, 0, "") else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_FIGURES GROUP=*");
        // Cancel changes nothing.
        let mut d = FiguresDialog::new(p.points().unwrap());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    fn submit(d: &mut FiguresDialog, group: usize, codes: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("points".to_string(), DialogValue::Choice { index: group, text: String::new() }),
            ("codes".to_string(), DialogValue::Text(codes.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn the_dialog_refuses_what_the_typed_form_would() {
        let p = edge_project("figures-dialog-bad");
        let mut d = FiguresDialog::new(p.points().unwrap());
        // An unknown code.
        assert!(matches!(submit(&mut d, 0, "XX"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("No figure code 'XX'") && d.error.as_deref().unwrap().contains("EP, FL"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "reopened");
        // A group with no points.
        assert!(matches!(submit(&mut d, 2, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no points"), "{:?}", d.error);
        // A code with a space, and an empty code between commas.
        assert!(matches!(submit(&mut d, 0, "EP FL"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one word"), "{:?}", d.error);
        assert!(matches!(submit(&mut d, 0, "EP,,FL"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one or more codes"), "{:?}", d.error);
        // A group the typed line can't carry.
        let mut store = p.points().unwrap();
        store.push_group(PointGroup { name: "A=B".into(), points: vec![1, 2], ..Default::default() });
        let mut d = FiguresDialog::new(store);
        assert!(matches!(submit(&mut d, 3, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);
        // The next good OK dispatches.
        assert!(matches!(submit(&mut d, 0, "EP"), CommandStep::Dispatch(_)));
    }

    /// The dialog's OK on **All points** with a blank codes box must draw
    /// every code, not reopen the dialog: `figures()` treats a bare call as
    /// the dialog's own.
    #[test]
    fn the_all_points_dispatch_draws_through_figures_without_reopening_the_dialog() {
        // `figures()` finds its project through the user settings; point
        // them at the temp project for this test, then put the old value
        // back. The lock keeps another test from reading them meanwhile.
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let p = edge_project("figures-all-dispatch");
        let config = civil_engine::test_support::TempDir::new("ocs-config-figures-all");
        let old = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        crate::project::Settings {
            projects_root: p.dir.parent().expect("a project folder").to_path_buf(),
            current_project: Some(p.name.clone()),
            select_object: false,
        }
        .save()
        .unwrap();
        let mut d = FiguresDialog::new(p.points().unwrap());
        let CommandStep::Dispatch(line) = submit(&mut d, 0, "") else { panic!("expected a Dispatch") };
        let mut host = TestHost::new();
        let args = line.strip_prefix("RD_FIGURES ").expect("the command name and its arguments");
        figures(&mut host, args);
        match old {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 0, "the line draws instead of reopening the dialog");
        assert_eq!(host.doc.entities().count(), 2, "every code draws: EP and FL");
        assert_eq!(host.undo, ["Survey Figures"], "one undo group");
    }

    #[test]
    fn figures_under_two_points_are_reported_and_nothing_is_drawn() {
        let p = edge_project("figures-short");
        let mut store = p.points().unwrap();
        store.points.retain(|q| q.number != 4);
        p.save_points(&store).unwrap();
        let mut host = TestHost::new();
        // FL is left with one point: no figure at all, so nothing is drawn.
        let e = run_figures(&mut host, &p, args(None, Some(&["FL"]))).unwrap_err();
        assert!(e.contains("No figure has at least 2 points") && e.contains("FL at point 3"), "{e}");
        assert!(host.undo.is_empty(), "nothing drawn");
        // With EP too, EP draws and FL is reported as not made.
        let r = figures_for(&p.points().unwrap(), &args(None, None), &CodeSet::default()).unwrap();
        assert_eq!(r.figures.len(), 1);
        assert_eq!(r.short.len(), 1);
        assert_eq!((r.short[0].code.as_str(), r.short[0].numbers.as_slice()), ("FL", &[3u32][..]));
        run_figures(&mut host, &p, args(None, None)).unwrap();
        assert!(host.outputs.iter().any(|o| o.contains("No figure (under 2 points): FL at point 3.")), "{:?}", host.outputs);
    }

    #[test]
    fn the_command_draws_one_undo_group_and_a_rerun_replaces_the_figures() {
        let p = edge_project("figures-command");
        let mut host = TestHost::new();
        run_figures(&mut host, &p, args(None, None)).unwrap();
        assert_eq!(host.undo, ["Survey Figures"], "one undo group");
        assert!(host.layers.iter().any(|l| l == crate::figures::LAYER_FIGURE), "the layer is made first: {:?}", host.layers);
        assert_eq!(host.doc.entities().count(), 2, "EP and FL");
        // Each figure is reported with its count and lengths, then a summary.
        assert_eq!(host.infos.len(), 3, "{:?}", host.infos);
        assert!(host.infos[0].contains("figure 1: EP — 2 points, 10.00 m plan (10.05 m 3D)"), "{:?}", host.infos);
        // FL's points have no elevation: z is 0, so its 3D length is marked
        // unreliable with the points that make it so.
        assert!(
            host.infos[1].contains("figure 2: FL (closed) — 2 points, 20.00 m plan (20.00 m 3D, unreliable: no elevation at points 3-4)"),
            "{:?}",
            host.infos
        );
        assert!(host.infos[2].contains("2 figures from 4 points, 30.00 m plan; 2 entities on C-SURV-FIG"), "{:?}", host.infos);
        assert!(!host.records.is_empty());
        for record in host.records.values() {
            assert_eq!(record.application_name, draw::XDATA_APP);
            let tag = Tag::from_record(record).unwrap();
            assert_eq!(tag, Tag::figures());
        }
        // Only EP, and again only EP: the old figures go.
        run_figures(&mut host, &p, args(None, Some(&["EP"]))).unwrap();
        assert_eq!(host.doc.entities().count(), 1);
        run_figures(&mut host, &p, args(None, Some(&["EP"]))).unwrap();
        assert_eq!(host.doc.entities().count(), 1, "a rerun leaves no duplicates");
        assert_eq!(host.undo, ["Survey Figures", "Survey Figures", "Survey Figures"]);
        let EntityType::Polyline3D(pl) = host.doc.entities().next().unwrap() else { panic!("not a 3D polyline") };
        assert_eq!(pl.common.layer, crate::figures::LAYER_FIGURE);
        assert_eq!(pl.vertices.len(), 2);
    }

    /// A temp project whose points hold a curved figure (CB: line, quarter
    /// arc of radius 10, line) and a 3-point rectangle (BLD).
    fn curve_project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let h = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
        let mut store = PointStore {
            points: vec![
                pt(1, 0.0, -10.0, Some(5.0), "CB start"),
                pt(2, 0.0, 10.0, Some(5.0), "CB cv"),
                pt(3, h, h, Some(5.0), "CB"),
                pt(4, 10.0, 0.0, Some(5.0), "CB ecv"),
                pt(5, 20.0, 0.0, Some(5.0), "CB END"),
                pt(11, 100.0, 0.0, Some(1.0), "BLD BEG"),
                pt(12, 100.0, 10.0, Some(1.0), "BLD"),
                pt(13, 104.0, 6.0, Some(1.0), "BLD rect"),
            ],
            ..Default::default()
        };
        store.ensure_all_points();
        p.save_points(&store).unwrap();
        p
    }

    #[test]
    fn curves_and_rectangles_draw_and_the_project_code_set_renames_the_codes() {
        let p = curve_project("figures-curves");
        // No file: the defaults. BCV/ECV are not used in the descriptions, so
        // CB is one 5-point polyline and BLD, with RECT in lower case, a rectangle.
        let mut host = TestHost::new();
        run_figures(&mut host, &p, args(None, Some(&["BLD"]))).unwrap();
        let EntityType::Polyline3D(pl) = host.doc.entities().next().unwrap() else { panic!("not a 3D polyline") };
        assert!(pl.flags.closed);
        assert_eq!(pl.vertices.len(), 4);
        assert!(host.infos.iter().any(|i| i.contains("figure 1: BLD (closed) — 4 points, 28.00 m plan")), "{:?}", host.infos);

        // A code-set file renames START/CV/ECV; a bad line is named, not fatal.
        std::fs::write(p.dir.join("figure_codes.txt"), "beg=start\nbcv=cv\necv=ecv\nbogus line\nEND=cv\n").unwrap();
        let mut host = TestHost::new();
        run_figures(&mut host, &p, args(None, Some(&["CB"]))).unwrap();
        let kinds: Vec<&str> = host
            .doc
            .entities()
            .map(|e| match e {
                EntityType::Polyline3D(_) => "polyline",
                EntityType::Arc(_) => "arc",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["polyline", "arc", "polyline"]);
        assert!(host.outputs.iter().any(|o| o.contains("Code set ignored") && o.contains("line 4 'bogus line'")), "{:?}", host.outputs);
        assert!(host.outputs.iter().any(|o| o.contains("line 5 'END=cv'") && o.contains("already")), "{:?}", host.outputs);
        // 20 m lead-in + a quarter of a 10 m circle + 10 m lead-out.
        let want = format!("{:.2} m plan", 20.0 + 5.0 * std::f64::consts::PI + 10.0);
        assert!(host.infos.iter().any(|i| i.contains(&want)), "{want} in {:?}", host.infos);
    }

    #[test]
    fn the_group_and_codes_narrow_the_figures() {
        let p = edge_project("figures-narrow");
        let store = p.points().unwrap();
        let r = figures_for(&store, &args(Some("Edge"), Some(&["EP"])), &CodeSet::default()).unwrap();
        assert_eq!(r.figures.len(), 1);
        assert_eq!(r.figures[0].points.len(), 2);
        // GROUP=* is every point, as the dialog's All points is.
        assert_eq!(figures_for(&store, &args(Some("*"), None), &CodeSet::default()).unwrap().figures.len(), 2);
        // An unknown group names the groups there are.
        let e = figures_for(&store, &args(Some("Nope"), None), &CodeSet::default()).unwrap_err();
        assert!(e.contains("No point group named 'Nope'") && e.contains("Edge") && e.contains("Empty"), "{e}");
        // An unknown code lists the codes.
        let e = figures_for(&store, &args(None, Some(&["XX"])), &CodeSet::default()).unwrap_err();
        assert!(e.contains("No figure code 'XX'") && e.contains("EP, FL"), "{e}");
        // A group with no points says so.
        let e = figures_for(&store, &args(Some("Empty"), None), &CodeSet::default()).unwrap_err();
        assert!(e.contains("has no points"), "{e}");
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// [`run_figures`].
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
        infos: Vec<String>,
        outputs: Vec<String>,
        errors: Vec<String>,
        interactive: usize,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                doc: Document::new(),
                layers: Vec::new(),
                records: Default::default(),
                undo: Vec::new(),
                infos: Vec::new(),
                outputs: Vec::new(),
                errors: Vec::new(),
                interactive: 0,
            }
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
        fn push_info(&mut self, msg: &str) {
            self.infos.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.outputs.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.into());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {
            self.interactive += 1;
        }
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
