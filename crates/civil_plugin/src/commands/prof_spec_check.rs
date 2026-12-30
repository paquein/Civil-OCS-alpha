// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_PROFSPECCHECK`: the Profile Designer backwards. A designed profile
//! is checked against the designer's spec (`ponding_criteria_resolved.md`,
//! through `civil_engine::profile_designer::check_design`, which uses the
//! designer's own validation), every failure is numbered and marked on the
//! profile views as a yellow circle with a short text label beside it
//! (`C-PROF-ISSUE-TXT`), a one-line readout counts them by rule
//! (`pissue::summary`), and a table of the issues goes where the user
//! picks. The check is kept with the project
//! (`profile-issues/<alignment>.json`) so the markers are redrawn with the
//! views until the next check or `CLEAR`.

use super::profile::{designer_ground, find_profile, redraw_views, BowSpec};
use crate::pissue::{self, IssueRecord, IssueRow, LAYER_PROF_ISSUE};
#[cfg(test)]
use crate::pissue::LAYER_PROF_ISSUE_TXT;
use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const CMD: &str = "RD_PROFSPECCHECK";

/// `RD_PROFSPECCHECK`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct SpecArgs {
    /// The profile's name as given (empty: the only design profile).
    name: String,
    align: Option<String>,
    eg: Option<String>,
    cb: Option<Vec<u32>>,
    group: Option<String>,
    bow: Option<String>,
    curb: Option<f64>,
    walk: Option<f64>,
    spacing: Option<f64>,
    /// `AT=x,y` (or the pick's `x:y`): draw the table there after the check.
    at: Option<[f64; 2]>,
    /// `TABLE=x,y`: only move the table of the last check there.
    table: Option<[f64; 2]>,
    /// `NOTABLE`: check without asking where the table goes.
    notable: bool,
    /// `CLEAR`: remove the profile's markers and table.
    clear: bool,
}

/// `x,y` or `x:y` as a finite point.
fn point_arg(k: &str, v: &str) -> Result<[f64; 2], String> {
    let (x, y) = v.split_once([',', ':']).ok_or_else(|| format!("{k}={v}: needs x,y"))?;
    let num = |t: &str| t.parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(|| format!("{k}={v}: needs x,y"));
    Ok([num(x)?, num(y)?])
}

fn spec_args(args: &str) -> Result<SpecArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("Name the profile to check (a picked entity is not a profile).".into());
    }
    let mut out = SpecArgs::default();
    let mut words = Vec::new();
    for w in rest.split_whitespace() {
        match w.to_ascii_uppercase().as_str() {
            "CLEAR" => out.clear = true,
            "NOTABLE" => out.notable = true,
            _ => words.push(w),
        }
    }
    out.name = words.join(" ");
    for (k, v) in &opts {
        match k.as_str() {
            "ALIGN" | "ALIGNMENT" => out.align = Some(v.clone()),
            "EG" => out.eg = Some(v.clone()),
            "CB" => out.cb = Some(civil_engine::points::parse_range(v).map_err(|e| e.to_string())?),
            "CBGROUP" => out.group = Some(v.clone()),
            "BOW" => out.bow = Some(v.clone()),
            "CURB" => {
                out.curb = Some(match v.to_ascii_uppercase().as_str() {
                    "STANDARD" => 0.16,
                    "ROLLED" => 0.075,
                    _ => return Err(format!("CURB={v}: STANDARD or ROLLED")),
                })
            }
            "WALK" => out.walk = Some(v.parse::<f64>().ok().filter(|w| w.is_finite() && *w >= 0.0).ok_or_else(|| format!("WALK={v}: needs a width in m"))?),
            "SPACING" => out.spacing = Some(v.parse::<f64>().ok().filter(|w| w.is_finite() && *w >= 0.0).ok_or_else(|| format!("SPACING={v}: needs a distance in m (0 for no minimum)"))?),
            "AT" => out.at = Some(point_arg(k, v)?),
            "TABLE" => out.table = Some(point_arg(k, v)?),
            _ => return Err(format!("Unknown option '{k}' (ALIGN, EG, CB, CBGROUP, BOW, CURB, WALK, SPACING, AT, TABLE)")),
        }
    }
    if out.cb.is_some() && out.group.is_some() {
        return Err("Give CB= or CBGROUP=, not both.".into());
    }
    if out.bow.is_none() && (out.curb.is_some() || out.walk.is_some()) {
        return Err("CURB= and WALK= go with BOW=<profile>.".into());
    }
    let others = out.eg.is_some() || out.cb.is_some() || out.group.is_some() || out.bow.is_some() || out.spacing.is_some() || out.at.is_some() || out.notable;
    if (out.clear || out.table.is_some()) && others {
        return Err("CLEAR and TABLE= take only the profile (and ALIGN=).".into());
    }
    if out.clear && out.table.is_some() {
        return Err("CLEAR or TABLE=, not both.".into());
    }
    Ok(out)
}

/// The rules line of the report, from the parameters the check used.
fn rules_line(params: &civil_engine::profile_designer::DesignParams) -> String {
    let pct = |g: f64| {
        let s = format!("{:.2}", g * 100.0);
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    format!(
        "Rules: low points only at catch basins; grade floor {} % (target {} %), maximum {} %; catch basin rim within {:.0} mm; a PVI closer than {} m to its neighbour only if needed. The distance from the ground is information, not a rule (listed past {:.0} mm)",
        pct(params.hard_min_grade),
        pct(params.min_grade),
        pct(params.max_grade),
        params.cb_tol * 1000.0,
        params.min_pvi_spacing,
        params.tol * 1000.0
    )
}

/// What a check made: the record to store, the report file and the notes
/// to print first.
#[derive(Debug)]
pub(super) struct CheckOutcome {
    pub record: IssueRecord,
    pub report: String,
    pub notes: Vec<String>,
    /// What the check says that is not an issue: how many low points sit
    /// at catch basins, then where the design leaves the ground
    /// ([`info_lines`]).
    pub info: Vec<String>,
}

/// The heading of the ground-fit lines: they are not issues.
const GROUND_FIT_HEAD: &str = "For information, not issues (the design fills or cuts whatever drainage takes):";

/// What a check says besides its issues, as lines: the low points
/// against the catch basins, then where the design is farther from the
/// ground than the spec's target, under [`GROUND_FIT_HEAD`]. Stations
/// read as stations (`0+158.83`), as in the issue list.
fn info_lines(run: &civil_engine::profile_designer::CheckRun) -> Vec<String> {
    let sta = |s: f64| civil_engine::format::format_station(s, 2);
    let mut lines = vec![format!("Low points: {}", run.low_points.summary())];
    if !run.ground_fit.is_empty() {
        lines.push(GROUND_FIT_HEAD.to_owned());
        for f in &run.ground_fit {
            let over = f.to.map(|to| format!(" (farthest between {} and {})", sta(f.from), sta(to))).unwrap_or_default();
            lines.push(format!("  Design is {:.0} mm {} ground at {}{over}", f.distance.abs() * 1000.0, if f.distance >= 0.0 { "above" } else { "below" }, sta(f.station)));
        }
    }
    lines
}

/// The check of `fg` against `eg`, the catch basins (COGO points stationed
/// on `a`, as the designer takes them) and the optional back of walk, with
/// the project's maximum grade and `spacing` (`None`: the designer's 5 m).
pub(super) fn spec_check_run(
    p: &Project,
    a: &Alignment,
    fg: &civil_engine::profile::ProfileData,
    eg: &civil_engine::profile::ProfileData,
    cbs: Option<&[&civil_engine::points::CogoPoint]>,
    bow: Option<BowSpec>,
    spacing: Option<f64>,
) -> Result<CheckOutcome, String> {
    use civil_engine::profile_designer as pd;
    let aname = a.name.clone().unwrap_or_default();
    if fg.name.eq_ignore_ascii_case(&eg.name) {
        return Err(format!("'{}' is the ground profile; name the design profile to check.", fg.name));
    }
    let mut notes = Vec::new();
    let ground = designer_ground(a, eg, &mut notes)?;
    let design = designer_ground(a, fg, &mut notes)?;
    let mut against = format!("ground '{}'", eg.name);
    let cb_list: Option<Vec<pd::CatchBasin>> = match cbs {
        None => {
            against += "; no catch basins";
            None
        }
        Some(pts) => {
            let mut list = Vec::new();
            for k in crate::report::stakes(a, pts.iter().copied()) {
                match k.at {
                    Some((sta, _)) => list.push(pd::CatchBasin { station: sta, elevation: k.point.elevation }),
                    None => notes.push(format!("Point {} is not beside '{aname}': skipped.", k.point.number)),
                }
            }
            if list.is_empty() {
                return Err(format!("None of the catch basin points is beside '{aname}'."));
            }
            list.sort_by(|x, y| x.station.total_cmp(&y.station));
            against += &format!("; {} at {}", plural(list.len(), "catch basin"), list.iter().map(|c| civil_engine::format::format_station(c.station, 2)).collect::<Vec<_>>().join(", "));
            Some(list)
        }
    };
    let bow_pts = match &bow {
        Some(b) => {
            against += &format!("; back of walk '{}' (curb {:.0} mm, walk {} m)", b.profile.name, b.curb_rise * 1000.0, b.walk_width);
            Some(designer_ground(a, b.profile, &mut notes)?)
        }
        None => None,
    };
    let bow_in = bow.as_ref().zip(bow_pts.as_deref()).map(|(b, pts)| pd::BowInput { pts, curb_rise: b.curb_rise, walk_width: b.walk_width });
    let mut params = pd::DesignParams::default();
    if let Some(g) = p.criteria().max_grade {
        params.max_grade = g / 100.0;
    }
    if let Some(s) = spacing {
        params.min_pvi_spacing = s;
    }
    let run = pd::check_design(&ground, &design, cb_list.as_deref(), bow_in, &params).map_err(|e| e.to_string())?;
    let info = info_lines(&run);
    notes.extend(run.warnings);
    let issues = run
        .issues
        .iter()
        .enumerate()
        .map(|(i, is)| IssueRow { number: i + 1, station: is.station, to: is.to, note: is.note.clone(), review: is.kind.is_review(), rule: is.kind.rule().into(), short: is.short() })
        .collect();
    let record = IssueRecord { alignment: aname, profile: fg.name.clone(), against, issues, table: None };
    let mut report = pissue::report_text(&record, &rules_line(&params));
    report.push('\n');
    for line in &info {
        report.push_str(line);
        report.push('\n');
    }
    Ok(CheckOutcome { record, report, notes, info })
}

/// The inputs `args` name, from the project: the profile to check, the
/// ground profile (EG, by default the alignment's first surface profile),
/// the catch basin points and the back-of-walk spec.
struct Resolved {
    a: Alignment,
    fg: civil_engine::profile::ProfileData,
    eg: civil_engine::profile::ProfileData,
    cbs: Option<Vec<civil_engine::points::CogoPoint>>,
    bow: Option<(civil_engine::profile::ProfileData, f64, f64)>,
}

fn resolve(p: &Project, sa: &SpecArgs) -> Result<Resolved, String> {
    let fg = find_profile(p, &sa.name, sa.align.as_deref())?;
    let aname = fg.alignment.clone();
    let a = Alignment::new(&p.alignment(&aname)?).map_err(|e| e.to_string())?;
    let eg = match &sa.eg {
        Some(n) => find_profile(p, n, Some(&aname))?,
        None => p
            .profiles(&aname)
            .into_iter()
            .find(|q| matches!(q.source, civil_engine::profile::Source::Surface { .. }))
            .ok_or_else(|| format!("'{aname}' has no surface profile; name the ground profile: EG=<profile>."))?,
    };
    let cbs = if sa.cb.is_some() || sa.group.is_some() {
        let store = p.points()?;
        let pts: Vec<civil_engine::points::CogoPoint> = match (&sa.group, &sa.cb) {
            (Some(g), _) => store.select(Some(g)).map_err(|e| e.to_string())?.into_iter().cloned().collect(),
            (_, Some(r)) => store.points.iter().filter(|q| r.binary_search(&q.number).is_ok()).cloned().collect(),
            _ => unreachable!(),
        };
        if pts.is_empty() {
            return Err("No catch basin points found.".into());
        }
        Some(pts)
    } else {
        None
    };
    let bow = sa.bow.as_ref().map(|n| find_profile(p, n, Some(&aname))).transpose()?.map(|pr| (pr, sa.curb.unwrap_or(0.16), sa.walk.unwrap_or(DEFAULT_WALK)));
    Ok(Resolved { a, fg, eg, cbs, bow })
}

/// [`spec_check_run`] on what `args` name.
fn check_from_args(p: &Project, sa: &SpecArgs) -> Result<CheckOutcome, String> {
    let r = resolve(p, sa)?;
    let cbs: Option<Vec<&civil_engine::points::CogoPoint>> = r.cbs.as_ref().map(|v| v.iter().collect());
    let bow = r.bow.as_ref().map(|(pr, curb, walk)| BowSpec { profile: pr, curb_rise: *curb, walk_width: *walk });
    spec_check_run(p, &r.a, &r.fg, &r.eg, cbs.as_deref(), bow, sa.spacing)
}

fn table_tag(rec: &IssueRecord) -> Tag {
    Tag::bare("PISSUE", &rec.key())
}

/// The issue table drawn at `at`, replacing the profile's old one, and
/// its corner recorded.
fn draw_table(host: &mut dyn HostApi, p: &Project, rec: &mut IssueRecord, at: [f64; 2]) -> Result<usize, String> {
    let set = p.label_set_for(&rec.alignment);
    let tag = table_tag(rec);
    draw::erase_tagged(host, &[LAYER_PROF_ISSUE], &tag);
    let n = draw::add_tagged(host, pissue::table_entities(rec, at, set.text_height, set.station_format), &tag);
    rec.table = Some(at);
    p.save_profile_issues(rec)?;
    Ok(n)
}

/// `RD_PROFSPECCHECK [profile] [ALIGN=<alignment>] [EG=<profile>]
/// [CB=<point numbers> | CBGROUP=<group>] [BOW=<profile> [CURB=STANDARD|ROLLED]
/// [WALK=<m>]] [SPACING=<m>] [AT=x,y | NOTABLE]`, `RD_PROFSPECCHECK <profile>
/// TABLE=x,y`, `RD_PROFSPECCHECK <profile> CLEAR`: checks a design profile
/// against the Profile Designer's spec with the designer's own rules
/// (`check_design`), prints and writes the issues
/// (`reports/<alignment>_<profile>_check.txt`), marks them on the
/// alignment's profile views and asks where the table goes. No arguments
/// opens [`SpecDialog`].
pub fn prof_spec_check(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = SpecDialog::from_project(&p)?;
            if d.designs.is_empty() {
                return Err(format!("Project '{}' has no design profile to check. Make one with RD_PROFILEDESIGN or RD_PVI.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let sa = spec_args(args)?;
        if sa.clear {
            let pr = find_profile(&p, &sa.name, sa.align.as_deref())?;
            let rec = IssueRecord { alignment: pr.alignment.clone(), profile: pr.name.clone(), against: String::new(), issues: Vec::new(), table: None };
            p.remove_profile_issues(&pr.alignment, &pr.name)?;
            host.push_undo(&undo_cmd(CMD));
            let erased = draw::erase_tagged(host, &[LAYER_PROF_ISSUE], &table_tag(&rec));
            let n = redraw_views(host, &p, Some(&pr.alignment))?;
            if erased > 0 || n > 0 {
                host.bump_geometry();
                host.set_dirty();
            }
            host.push_info(&format!("Civil-OCS: '{}' check cleared: its markers and table are gone; {n_profile_view} redrawn.", pr.name, n_profile_view = plural(n, "profile view")));
            return Ok(());
        }
        if let Some(at) = sa.table {
            let pr = find_profile(&p, &sa.name, sa.align.as_deref())?;
            let mut rec = p
                .profile_issues(&pr.alignment)
                .into_iter()
                .find(|r| r.profile.eq_ignore_ascii_case(&pr.name))
                .ok_or_else(|| format!("'{}' has no check stored; run RD_PROFSPECCHECK {} first.", pr.name, pr.name.replace(' ', "_")))?;
            if rec.issues.is_empty() {
                return Err(format!("'{}' has no issues: nothing to tabulate.", pr.name));
            }
            host.push_undo(&undo_cmd(CMD));
            draw::ensure_layers(host);
            let n = draw_table(host, &p, &mut rec, at)?;
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: issue table of '{}' ({} rows, {n_entities}) at {}, {}.", pr.name, rec.issues.len(), at[0], at[1], n_entities = plural(n, "entity")));
            return Ok(());
        }

        let out = check_from_args(&p, &sa)?;
        let mut rec = out.record;
        let (aname, pname) = (rec.alignment.clone(), rec.profile.clone());
        for n in &out.notes {
            host.push_output(&format!("  {n}"));
        }
        host.push_output(&format!("  Checked '{pname}' against {}.", rec.against));
        // The quick readout first, then each issue with its station.
        host.push_output(&format!("  {}", pissue::summary(&rec.issues)));
        for i in &rec.issues {
            host.push_output(&format!("  {:>3}  {:<22} {}", i.number, i.station_text(), i.note));
        }
        // Not issues: the low points, and where the design leaves the ground.
        for line in &out.info {
            host.push_output(&format!("  {line}"));
        }
        let path = p.dir.join("reports").join(format!("{}_{}_check.txt", project::file_stem(&aname), project::file_stem(&pname)));
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("Cannot create {}: {e}", path.parent().unwrap().display()))?;
        civil_engine::history::write(&path, &out.report).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;

        let old = p.profile_issues(&aname).into_iter().find(|r| r.profile.eq_ignore_ascii_case(&pname));
        host.push_undo(&undo_cmd(CMD));
        draw::ensure_layers(host);
        let tag = table_tag(&rec);
        if rec.issues.is_empty() {
            p.remove_profile_issues(&aname, &pname)?;
            draw::erase_tagged(host, &[LAYER_PROF_ISSUE], &tag);
            let n = redraw_views(host, &p, Some(&aname))?;
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: '{pname}' on '{aname}' meets the design spec: no issues; {n_profile_view} redrawn; report in {}.", path.display(), n_profile_view = plural(n, "profile view")));
            return Ok(());
        }
        rec.table = old.as_ref().and_then(|o| o.table);
        p.save_profile_issues(&rec)?;
        let views = redraw_views(host, &p, Some(&aname))?;
        // The table: at AT=, else where the old one is drawn (its rows are
        // stale), else nowhere until the pick below.
        let drawn = draw::drawn_names(host, &[LAYER_PROF_ISSUE], "PISSUE").iter().any(|d| d.eq_ignore_ascii_case(&rec.key()));
        draw::erase_tagged(host, &[LAYER_PROF_ISSUE], &tag);
        let origin = sa.at.or(rec.table.filter(|_| drawn));
        if let Some(at) = origin {
            draw_table(host, &p, &mut rec, at)?;
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: '{pname}' on '{aname}': {}. Markers and labels on {views_profile_view}{}; report in {}.",
            pissue::summary(&rec.issues),
            match origin {
                Some(at) => format!("; table at {}, {}", at[0], at[1]),
                None => String::new(),
            },
            path.display()
        , views_profile_view = plural(views, "profile view")));
        if sa.at.is_none() && !sa.notable {
            match (carried_token(&pname), carried_token(&aname)) {
                (Some(pt), Some(at)) => host.start_interactive(crate::commands::polished(Box::new(PickIssueTable { line: format!("{CMD} {pt} ALIGN={at}") }))),
                _ => host.push_output(&say_the_buttons(&format!("  The table pick is skipped: the typed line can't carry '{pname}' on '{aname}'; use RD_PROFSPECCHECK ... AT=x,y."))),
            }
        }
        Ok(())
    });
}

/// After a typed check with issues: where the table goes. Enter skips it
/// (an old table, if drawn, was already redrawn in place).
struct PickIssueTable {
    /// `RD_PROFSPECCHECK <profile> ALIGN=<alignment>`, to take `TABLE=`.
    line: String,
}

impl InteractiveCommand for PickIssueTable {
    fn prompt(&self) -> String {
        format!("{CMD}  Pick the table location, Enter for no table:")
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("{} TABLE={}:{}", self.line, pt[0], pt[1]))
    }
    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

/// How the [`SpecDialog`] gives the catch basins.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CbMode {
    None,
    Numbers,
    Group,
}

impl CbMode {
    const ALL: [Self; 3] = [Self::None, Self::Numbers, Self::Group];
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Numbers => "Point numbers (typed below)",
            Self::Group => "A point group (chosen below)",
        }
    }
}

/// One profile as the dialog sees it.
#[derive(Debug, Clone, PartialEq)]
struct DialogProfile {
    alignment: String,
    name: String,
    surface: bool,
    design: bool,
}

/// The walk width the typed form takes when WALK= is not given (the
/// designer's).
const DEFAULT_WALK: f64 = 1.5;
/// The minimum PVI spacing when SPACING= is not given (the designer's).
const DEFAULT_SPACING: f64 = 5.0;

/// The bare `RD_PROFSPECCHECK` dialog, in two steps. First the inputs,
/// as the Profile Designer's: the design profile to check, the ground
/// profile (EG), the catch basins, the back-of-walk profile with its curb
/// and walk width, and the PVI spacing. OK builds the typed line, reads it
/// back through [`spec_args`], runs the check from the project's files and
/// shows the issues in a second dialog. Its OK then asks where the table
/// goes (the same interactive takes the pick) and dispatches the line with
/// `AT=`; Enter at the pick dispatches it with `NOTABLE`. With no issues
/// the line is dispatched with `NOTABLE` (old markers go). Cancel changes
/// nothing: the dialog's own check writes nothing.
struct SpecDialog {
    project: Project,
    profiles: Vec<DialogProfile>,
    /// The design profiles offered, as (alignment, name).
    designs: Vec<(String, String)>,
    /// The surface profiles of the checked profile's alignment, offered
    /// for EG after Default (hunt 4: every alignment's were listed).
    egs: Vec<String>,
    /// The profiles of that alignment, offered for BOW after None.
    bows: Vec<String>,
    store: civil_engine::points::PointStore,
    profile: usize,
    eg: usize,
    cbs: CbMode,
    value: String,
    bow: usize,
    rolled: bool,
    walk: String,
    spacing: String,
    error: Option<String>,
    /// The second step: the line to dispatch and the issues it found.
    result: Option<(String, Vec<IssueRow>, Vec<String>)>,
    /// The line waiting for the table pick.
    picking: Option<String>,
    closed: bool,
}

impl SpecDialog {
    fn from_project(p: &Project) -> Result<Self, String> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let profiles = aligns
            .iter()
            .flat_map(|a| {
                p.profiles(a).into_iter().map(move |f| DialogProfile {
                    alignment: a.clone(),
                    surface: matches!(f.source, civil_engine::profile::Source::Surface { .. }),
                    design: f.source == civil_engine::profile::Source::Layout && f.superimposed_of.is_none(),
                    name: f.name,
                })
            })
            .collect();
        Ok(Self::new(profiles, p.points()?, Project { name: p.name.clone(), dir: p.dir.clone() }))
    }

    /// The profiles of design `profile`'s alignment the EG list
    /// (`surface_only`) or the BOW list offers.
    fn listed(designs: &[(String, String)], profiles: &[DialogProfile], profile: usize, surface_only: bool) -> Vec<String> {
        let Some((a, _)) = designs.get(profile) else { return Vec::new() };
        profiles.iter().filter(|f| f.alignment == *a && (f.surface || !surface_only)).map(|f| f.name.clone()).collect()
    }

    /// Go to design `profile`: its alignment's profiles fill the two
    /// lists, and a chosen EG or BOW stays when that alignment has one of
    /// the name (else Default, None).
    fn go_to(&mut self, profile: usize, eg: usize, bow: usize) {
        let kept = |list: &[String], i: usize| i.checked_sub(1).and_then(|i| list.get(i)).cloned();
        let (eg_name, bow_name) = (kept(&self.egs, eg), kept(&self.bows, bow));
        self.profile = profile;
        self.egs = Self::listed(&self.designs, &self.profiles, profile, true);
        self.bows = Self::listed(&self.designs, &self.profiles, profile, false);
        let at = |list: &[String], name: Option<String>| name.and_then(|n| list.iter().position(|x| x.eq_ignore_ascii_case(&n))).map_or(0, |i| i + 1);
        self.eg = at(&self.egs, eg_name);
        self.bow = at(&self.bows, bow_name);
    }

    fn new(profiles: Vec<DialogProfile>, store: civil_engine::points::PointStore, project: Project) -> Self {
        let designs: Vec<(String, String)> = profiles.iter().filter(|f| f.design).map(|f| (f.alignment.clone(), f.name.clone())).collect();
        let (egs, bows) = (Self::listed(&designs, &profiles, 0, true), Self::listed(&designs, &profiles, 0, false));
        Self {
            project,
            profiles,
            designs,
            egs,
            bows,
            store,
            profile: 0,
            eg: 0,
            cbs: CbMode::None,
            value: String::new(),
            bow: 0,
            rolled: false,
            walk: DEFAULT_WALK.to_string(),
            spacing: DEFAULT_SPACING.to_string(),
            error: None,
            result: None,
            picking: None,
            closed: false,
        }
    }

    /// The stored name of the profile on `align` that `token` names, as
    /// [`find_named`] resolves it.
    fn resolve(&self, align: &str, token: &str) -> Option<&str> {
        let on: Vec<&DialogProfile> = self.profiles.iter().filter(|f| f.alignment == align).collect();
        let names: Vec<&str> = on.iter().map(|f| f.name.as_str()).collect();
        find_named(&names, token).map(|i| on[i].name.as_str())
    }

    fn dialog(&self) -> DialogDef {
        if let Some((_, issues, info)) = &self.result {
            return self.result_dialog(issues, info);
        }
        let mut d = DialogDef::new("Spec Check (Profile)").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let groups = if self.store.groups.is_empty() { "none".to_owned() } else { self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ") };
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Checks a design profile against the spec of Design Profile: within 55 mm of the ground (75 mm cap), every grade between 0.35 % \
                 (0.5 % target) and the project's maximum, low points only at catch basins, catch basin rims within 75 mm, the back of walk at or \
                 below the existing one, and no needless PVIs closer than the spacing. Each issue is numbered and labelled on the profile views and listed in a \
                 table you place. The project has {}; groups: {groups}.",
                plural(self.store.points.len(), "point")
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "profile".into(),
            label: "Profile to check:".into(),
            options: self.designs.iter().map(|(a, n)| format!("{n} ({a})")).collect(),
            default_index: self.profile,
        })
        .with_control(DialogControl::Choice {
            id: "eg".into(),
            label: "Ground profile (EG):".into(),
            options: std::iter::once("Default (the alignment's first surface profile)".to_owned()).chain(self.egs.iter().cloned()).collect(),
            default_index: self.eg,
        })
        .with_control(DialogControl::Choice {
            id: "cb".into(),
            label: "Catch basins:".into(),
            options: CbMode::ALL.iter().map(|m| m.label().to_owned()).collect(),
            default_index: CbMode::ALL.iter().position(|m| *m == self.cbs).unwrap_or(0),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Catch basin numbers (10-20,25):".into(), default: if self.cbs == CbMode::Group { String::new() } else { self.value.clone() } })
        .with_control(super::group_pick::one_control("Catch basins' point group", &super::group_pick::names(&self.store), if self.cbs == CbMode::Group { &self.value } else { "" }))
        .with_control(DialogControl::Choice {
            id: "bow".into(),
            label: "Back-of-walk profile (BOW):".into(),
            options: std::iter::once("None".to_owned()).chain(self.bows.iter().cloned()).collect(),
            default_index: self.bow,
        })
        .with_control(DialogControl::Choice {
            id: "curb".into(),
            label: "Curb (with BOW):".into(),
            options: vec!["Standard (160 mm rise)".into(), "Rolled (75 mm rise)".into()],
            default_index: usize::from(self.rolled),
        })
        .with_control(DialogControl::Text { id: "walk".into(), label: "Walk width, m (with BOW):".into(), default: self.walk.clone() })
        .with_control(DialogControl::Text { id: "spacing".into(), label: "Minimum PVI spacing, m (0 = none):".into(), default: self.spacing.clone() })
        .submit_label("Check")
    }

    /// The second step: the issues found, what the check says for
    /// information (`info`), and Pick Table Corner (or Close).
    fn result_dialog(&self, issues: &[IssueRow], info: &[String]) -> DialogDef {
        let (align, name) = &self.designs[self.profile];
        // A button named Close leaves the drawing alone (ux review P3-2):
        // with old markers to remove, it says so.
        let old = issues.is_empty() && self.project.profile_issues(align).iter().any(|r| r.profile.eq_ignore_ascii_case(name));
        // The quick readout on its own line, then what to do next.
        let mut next = None;
        let text = if issues.is_empty() {
            format!("'{name}' on '{align}' meets the design spec: no issues.{}", if old { " Its markers and table from an earlier check are removed." } else { "" })
        } else {
            next = Some("Each is numbered and labelled on the alignment's profile views. Pick Table Corner, then pick where the table goes (Enter: no table).");
            format!("'{name}' on '{align}': {}.", pissue::summary(issues))
        };
        let mut d = DialogDef::new("Spec Check (Profile)").width(640.0).with_control(DialogControl::InfoText { text, align_h: None });
        if let Some(text) = next {
            d = d.with_control(DialogControl::InfoText { text: text.into(), align_h: None });
        }
        // The low points, and the ground fit as information: the first few
        // places here, all of them on the command line and in the report.
        const SHOWN: usize = 6;
        if !info.is_empty() {
            let mut lines: Vec<String> = info.iter().take(SHOWN + 2).cloned().collect();
            if info.len() > SHOWN + 2 {
                lines.push(format!("  … and {} more in the report.", info.len() - (SHOWN + 2)));
            }
            d = d.with_control(DialogControl::InfoText { text: lines.join("\n"), align_h: None });
        }
        if !issues.is_empty() {
            d = d.with_control(DialogControl::Table {
                id: "issues".into(),
                label: Some("Issues:".into()),
                headers: vec!["No.".into(), "Station".into(), "Issue".into()],
                rows: issues.iter().map(|i| vec![i.number.to_string(), i.station_text(), i.note.clone()]).collect(),
                allow_add: false,
                allow_delete: false,
            });
        }
        d.submit_label(match (issues.is_empty(), old) {
            (false, _) => "Pick Table Corner",
            (true, true) => "Remove Old Markers",
            (true, false) => "Close",
        })
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => Some(*index),
            _ => None,
        };
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        // The two profile lists are those of the checked profile's
        // alignment: read as shown, then follow a change of profile.
        let (eg, bow) = (choice("eg", self.egs.len() + 1).unwrap_or(self.eg), choice("bow", self.bows.len() + 1).unwrap_or(self.bow));
        let profile = choice("profile", self.designs.len()).unwrap_or(self.profile);
        if profile != self.profile {
            self.go_to(profile, eg, bow);
        } else {
            (self.eg, self.bow) = (eg, bow);
        }
        self.cbs = choice("cb", CbMode::ALL.len()).map_or(self.cbs, |i| CbMode::ALL[i]);
        self.value = text("value").unwrap_or_else(|| self.value.clone());
        // The group comes from its list (U5); a dialog answered without
        // the list gives it in the value, as before.
        if self.cbs == CbMode::Group {
            if let Some(g) = super::group_pick::one_read(&super::group_pick::names(&self.store), values) {
                self.value = g;
            }
        }
        self.rolled = choice("curb", 2).map_or(self.rolled, |i| i == 1);
        self.walk = text("walk").unwrap_or_else(|| self.walk.clone());
        self.spacing = text("spacing").unwrap_or_else(|| self.spacing.clone());

        let (a, name) = self.designs.get(self.profile).cloned().ok_or("choose a profile")?;
        let a = a.as_str();
        let Some(name_token) = carried_token(&name) else {
            return Err(format!("'{name}': the typed line can't carry this profile's name (single spaces between words; no = or #)"));
        };
        let Some(align_token) = carried_token(a) else {
            return Err(format!("'{a}': the typed line can't carry this alignment's name (single spaces between words; no = or #)"));
        };
        let mut line = format!("{CMD} {name_token} ALIGN={align_token}");
        let on = |n: &str| self.profiles.iter().find(|f| f.alignment == a && f.name.eq_ignore_ascii_case(n)).map(|f| f.name.clone());
        let eg = match self.eg {
            0 => match self.profiles.iter().find(|f| f.alignment == a && f.surface) {
                Some(f) => (f.name.clone(), None),
                None => return Err(format!("'{a}' has no surface profile to check against; make one with RD_PROFILESURF, or choose the ground profile")),
            },
            i => {
                let n = &self.egs[i - 1];
                let stored = on(n).ok_or_else(|| format!("'{a}' has no profile '{n}' (EG is on another alignment)"))?;
                let token = carried_token(&stored).ok_or_else(|| format!("'{stored}': the typed line can't carry this profile's name (single spaces only)"))?;
                line += &format!(" EG={token}");
                (stored.clone(), Some(stored))
            }
        };
        if name.eq_ignore_ascii_case(&eg.0) {
            return Err(format!("'{name}' is the ground profile; choose the design profile to check"));
        }
        let bow = match self.bow {
            0 => None,
            i => {
                let n = &self.bows[i - 1];
                Some(on(n).ok_or_else(|| format!("'{a}' has no profile '{n}' (BOW is on another alignment)"))?)
            }
        };
        let (mut cb, mut group) = (None, None);
        match self.cbs {
            CbMode::None if !self.value.is_empty() => {
                return Err(format!("'{}' is not used with no catch basins; clear the box, or choose point numbers or a point group", self.value));
            }
            CbMode::None => {}
            CbMode::Numbers => {
                let r = self.value.split(',').map(|part| part.split('-').map(str::trim).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(",");
                if r.is_empty() {
                    return Err("Give the catch basins' point numbers, such as 10-20,25.".into());
                }
                if r.contains(char::is_whitespace) {
                    return Err(format!("CB={}: numbers need a comma or - between them", self.value));
                }
                let nums = civil_engine::points::parse_range(&r).map_err(|e| format!("CB={r}: {e}"))?;
                if !nums.iter().any(|n| self.store.get(*n).is_some()) {
                    return Err(format!("CB={r}: no such points in the project"));
                }
                line += &format!(" CB={r}");
                cb = Some(nums);
            }
            CbMode::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the catch basins' point group (* for every point).".into());
                }
                if g == "*" {
                    line += " CBGROUP=*";
                    group = Some("*".to_owned());
                } else {
                    let Some(stored) = self.store.group(g) else {
                        return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                    };
                    let Some(group_token) = carried_token(&stored.name) else {
                        return Err(format!("'{}': the typed line can't carry this group's name in CBGROUP= (single spaces between words; no = or #)", stored.name));
                    };
                    line += &format!(" CBGROUP={group_token}");
                    group = Some(stored.name.clone());
                }
            }
        }
        if let Some(b) = &bow {
            let token = carried_token(b).ok_or_else(|| format!("'{b}': the typed line can't carry this profile's name (single spaces only)"))?;
            line += &format!(" BOW={token}");
        }
        let walk = match self.walk.as_str() {
            "" => None,
            w => Some(w.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0 && !w.contains(char::is_whitespace)).ok_or_else(|| format!("WALK={w}: needs a width in m"))?),
        };
        let walk = walk.filter(|w| *w != DEFAULT_WALK);
        if bow.is_none() && (self.rolled || walk.is_some()) {
            return Err("a rolled curb or a walk width other than 1.5 goes with a back-of-walk profile; choose BOW, or set the curb to Standard and the walk to 1.5".into());
        }
        if self.rolled {
            line += " CURB=ROLLED";
        }
        if walk.is_some() {
            line += &format!(" WALK={}", self.walk);
        }
        let spacing = match self.spacing.as_str() {
            "" => None,
            w => Some(w.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0 && !w.contains(char::is_whitespace)).ok_or_else(|| format!("SPACING={w}: needs a distance in m (0 for no minimum)"))?),
        };
        let spacing = spacing.filter(|w| *w != DEFAULT_SPACING);
        if spacing.is_some() {
            line += &format!(" SPACING={}", self.spacing);
        }
        // The typed form's own reading of the line OK would dispatch.
        let read = spec_args(line.strip_prefix(CMD).unwrap())?;
        let aligns: Vec<&str> = self.designs.iter().map(|(a, _)| a.as_str()).collect();
        let read_align = read.align.as_deref().and_then(|t| find_named(&aligns, t).map(|i| aligns[i]));
        let ok = read_align == Some(a)
            && self.resolve(a, &read.name) == Some(name.as_str())
            && read.eg.as_deref().map(|t| self.resolve(a, t)) == eg.1.as_deref().map(Some)
            && read.cb == cb
            && read.group.as_deref().and_then(|g| if g == "*" { Some(g) } else { self.store.group(g).map(|g| g.name.as_str()) }) == group.as_deref()
            && read.bow.as_deref().map(|t| self.resolve(a, t)) == bow.as_deref().map(Some)
            && read.curb == self.rolled.then_some(0.075)
            && read.walk == walk
            && read.spacing == spacing
            && !read.clear
            && !read.notable
            && read.at.is_none()
            && read.table.is_none();
        if !ok {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SpecDialog {
    /// Hunt 4 (F): the ground and back-of-walk lists follow the profile
    /// chosen, in the open dialog: they hold its alignment's profiles.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || self.result.is_some() || self.picking.is_some() || !super::dialog_rules::is_list_change(&event, &["profile"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        if self.picking.is_some() {
            return format!("{CMD}  Pick the table location, Enter for no table:");
        }
        match (&self.result, &self.error) {
            (Some(_), _) => format!("{CMD}  Check results:"),
            (None, Some(e)) => format!("{CMD}  {e}. Fix the values:"),
            (None, None) => format!("{CMD}  Profile spec check:"),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some(line) => CommandStep::Dispatch(format!("{line} {}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// At the table pick the corner mark follows the cursor, as from the
    /// typed form.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.picking {
            Some(_) => crate::station_pick::frame(pt, None, None, true),
            None => Vec::new(),
        }
    }
    /// Enter at the pick skips the table; while a dialog is open it keeps
    /// it; once answered it ends.
    fn on_enter(&mut self) -> CommandStep {
        if let Some(line) = self.picking.take() {
            return CommandStep::Dispatch(format!("{line} NOTABLE"));
        }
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
        if let Some((line, issues, _)) = self.result.take() {
            self.closed = true;
            if issues.is_empty() {
                return CommandStep::Dispatch(format!("{line} NOTABLE"));
            }
            self.picking = Some(line);
            return CommandStep::NeedPoint;
        }
        let line = match self.take(&values) {
            Ok(line) => line,
            Err(e) => {
                self.error = Some(e);
                return CommandStep::NeedPoint;
            }
        };
        // The check itself, from the project's files: what the typed line
        // will do, shown before anything is written.
        let sa = match spec_args(line.strip_prefix(CMD).unwrap_or_default()) {
            Ok(sa) => sa,
            Err(e) => {
                self.error = Some(e);
                return CommandStep::NeedPoint;
            }
        };
        match check_from_args(&self.project, &sa) {
            Ok(out) => {
                self.error = None;
                self.result = Some((line, out.record.issues, out.info));
                CommandStep::NeedPoint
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
    use super::super::profiles_hunt::{hunt_project, reloaded, save_design, with_config, TestHost};
    use super::*;
    use civil_engine::points::{CogoPoint, PointStore};
    use civil_engine::profile::{ProfileData, Pvi, Source};

    /// A ground profile on "Main Road" rising 1 % from `z0`, sampled every 5 m.
    fn ground(p: &Project, name: &str, len: f64, z0: f64) {
        let n = (len / 5.0) as usize;
        p.save_profile(&ProfileData {
            name: name.into(),
            alignment: "Main Road".into(),
            source: Source::Surface { surface: "EG".into(), offset: 0.0 },
            pvis: (0..=n).map(|i| Pvi::new(5.0 * i as f64, z0 + 0.01 * 5.0 * i as f64)).collect(),
            ..Default::default()
        })
        .unwrap();
    }

    fn run(p: &Project, args: &str) -> TestHost {
        let mut host = TestHost::new();
        with_config(p, || prof_spec_check(&mut host, args));
        host
    }

    fn pvi(s: f64, z: f64) -> Pvi {
        Pvi::new(s, z)
    }

    fn circles(host: &TestHost) -> Vec<(f64, f64, f64)> {
        host.doc
            .entities()
            .filter_map(|e| match e {
                EntityType::Circle(c) if c.common.layer == LAYER_PROF_ISSUE => Some((c.center.x, c.center.y, c.radius)),
                _ => None,
            })
            .collect()
    }

    /// The short labels beside the markers, and how many leaders they have.
    fn label_texts(host: &TestHost) -> (Vec<String>, usize) {
        let mut texts = Vec::new();
        let mut leaders = 0;
        for e in host.doc.entities().filter(|e| e.common().layer == LAYER_PROF_ISSUE_TXT) {
            match e {
                EntityType::Text(t) => texts.push(t.value.clone()),
                EntityType::Line(_) => leaders += 1,
                e => panic!("{e:?}"),
            }
        }
        (texts, leaders)
    }

    fn issue_texts(host: &TestHost) -> Vec<String> {
        host.doc
            .entities()
            .filter_map(|e| match e {
                EntityType::Text(t) if t.common.layer == LAYER_PROF_ISSUE => Some(t.value.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn args_read_as_documented() {
        let a = spec_args("FG ALIGN=Main_Road EG=EG CB=1-3,5 BOW=BOW CURB=ROLLED WALK=2 SPACING=0 AT=10,20").unwrap();
        assert_eq!(
            a,
            SpecArgs {
                name: "FG".into(),
                align: Some("Main_Road".into()),
                eg: Some("EG".into()),
                cb: Some(vec![1, 2, 3, 5]),
                group: None,
                bow: Some("BOW".into()),
                curb: Some(0.075),
                walk: Some(2.0),
                spacing: Some(0.0),
                at: Some([10.0, 20.0]),
                ..Default::default()
            }
        );
        assert_eq!(spec_args("FG TABLE=1:2").unwrap(), SpecArgs { name: "FG".into(), table: Some([1.0, 2.0]), ..Default::default() });
        assert_eq!(spec_args("My FG clear").unwrap(), SpecArgs { name: "My FG".into(), clear: true, ..Default::default() });
        assert_eq!(spec_args("FG NOTABLE CBGROUP=*").unwrap(), SpecArgs { name: "FG".into(), notable: true, group: Some("*".into()), ..Default::default() });
        assert!(spec_args("").unwrap().name.is_empty());
        for bad in ["FG CB=1 CBGROUP=x", "FG CURB=ROLLED", "FG CLEAR EG=x", "FG TABLE=1,2 AT=3,4", "FG CLEAR TABLE=1,2", "FG AT=x,y", "FG STEP=2", "#1A FG", "FG WALK=-1", "FG CURB=HIGH"] {
            assert!(spec_args(bad).is_err(), "{bad}");
        }
    }

    /// A designer output checks through the command, with the same
    /// inputs, with no hard issue. Its distance from the ground is not an
    /// issue (the designer fills whatever drainage takes and keeps its
    /// tangents long; user, 2026-12-01): it is listed for information,
    /// with how many low points sit at catch basins.
    #[test]
    fn a_designer_output_checks_clean() {
        use civil_engine::profile_designer as pd;
        let p = hunt_project("spec-clean", 200.0, false, 100.0);
        // Gently rolling ground every 2 m.
        let z = |s: f64| 100.0 + 0.02 * s + 0.3 * (s / 25.0).sin();
        p.save_profile(&ProfileData {
            name: "EG".into(),
            alignment: "Main Road".into(),
            source: Source::Surface { surface: "EG".into(), offset: 0.0 },
            pvis: (0..=100).map(|i| pvi(2.0 * i as f64, z(2.0 * i as f64))).collect(),
            ..Default::default()
        })
        .unwrap();
        let store = PointStore {
            points: vec![
                CogoPoint { number: 1, name: None, northing: 61.0, easting: 3.0, elevation: None, desc: "CB".into(), layer: None },
                CogoPoint { number: 2, name: None, northing: 150.0, easting: -3.0, elevation: Some(z(150.0) - 0.02), desc: "CB".into(), layer: None },
            ],
            ..Default::default()
        };
        p.save_points(&store).unwrap();
        let eg = p.profiles("Main Road").into_iter().find(|q| q.name == "EG").unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let cbs: Vec<&CogoPoint> = store.points.iter().collect();
        let out = super::super::profile::profile_design_run(&p, &a, &eg, Some(&cbs), None, "Design").unwrap();
        p.save_profile(&out.profile).unwrap();
        p.save_profile_views(&[crate::pview::ProfileView::new("V1", "Main Road", [0.0, 500.0])]).unwrap();

        let h = run(&p, "Design CB=1,2");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        // No hard issue, and the ground fit is no issue at all.
        let recs = reloaded(&p).profile_issues("Main Road");
        let hard: Vec<_> = recs.iter().flat_map(|r| r.issues.iter()).filter(|i| !i.review || i.rule == "ground fit" || i.note.contains("ground")).collect();
        assert!(hard.is_empty(), "{hard:?}");
        let gnd: Vec<_> = eg.pvis.iter().map(|q| pd::GroundPoint { station: q.station, elevation: q.elevation }).collect();
        let cb = [pd::CatchBasin { station: 61.0, elevation: None }, pd::CatchBasin { station: 150.0, elevation: Some(z(150.0) - 0.02) }];
        let design = pd::run_design(&gnd, Some(&cb), None, &pd::DesignParams::default()).unwrap();
        assert!(design.report.hard_min_violations.is_empty() && design.report.ponding_points.is_empty() && design.report.cb_violations.is_empty());
        let review: usize = recs.iter().flat_map(|r| r.issues.iter()).filter(|i| i.review).count();
        let own = usize::from(design.report.min_grade_violations.len() > design.report.hard_min_violations.len());
        if own == 0 {
            assert!(recs.is_empty() && circles(&h).is_empty() && h.interactive == 0);
            assert!(h.infos.iter().any(|m| m.contains("meets the design spec: no issues")), "{:?}", h.infos);
        } else {
            assert!(review >= 1, "{recs:?}");
            assert!(h.infos.iter().any(|m| m.contains("to review")), "{:?}", h.infos);
        }
        let report = std::fs::read_to_string(p.dir.join("reports").join(format!("{}_Design_check.txt", project::file_stem("Main Road")))).unwrap();
        assert!(report.starts_with("Profile check: Design on Main Road\nChecked against: ground 'EG'; 2 catch basins at 0+061.00, 0+150.00\nRules: low points only at catch basins; grade floor 0.35 %"), "{report}");
        assert!(report.contains("The distance from the ground is information, not a rule (listed past 55 mm)\n"), "{report}");
        // The summary: both low points are at the catch basins; and where
        // the design leaves the ground, as information after the issues.
        let low = "Low points: All 2 low points are at catch basins (2 of 2).";
        assert!(report.contains(&format!("\n{low}\n")) && h.infos.iter().any(|m| m.trim() == low), "{report}\n{:?}", h.infos);
        assert!(!design.report.tolerance_violations.is_empty(), "this design leaves the ground by more than 55 mm somewhere");
        let (issues, info) = report.split_once("\nFor information, not issues (the design fills or cuts whatever drainage takes):\n").expect("the ground fit is listed for information");
        assert!(!issues.contains("ground,") && !issues.contains("above ground") && !issues.contains("below ground"), "{report}");
        assert!(info.lines().all(|l| l.starts_with("  Design is ") && l.contains(" mm ") && l.contains(" ground at 0+")), "{info}");
        assert!(h.infos.iter().any(|m| m.trim().starts_with("Design is ") && m.contains(" ground at 0+")), "{:?}", h.infos);
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// A hand profile with a flat tangent, a sag with no catch basin and a
    /// PVI far off the ground: three numbered issues in station order, each
    /// marked on the view as a yellow circle with its number on the design
    /// line, listed on the command line and in the report; the table is
    /// asked for, then drawn where picked; a rerun replaces it all; CLEAR
    /// removes it.
    #[test]
    fn issues_are_marked_tabled_replaced_and_cleared() {
        let p = hunt_project("spec-issues", 200.0, false, 100.0);
        ground(&p, "EG", 200.0, 100.0);
        // 0.25 % from 100 to 120 (floor) down into a sag at 120 with no
        // catch basin (ponding), the design well under the 1 % ground from
        // 80 to 185: that is information, not an issue.
        save_design(&p, "FG", vec![pvi(0.0, 100.0), pvi(50.0, 100.5), pvi(100.0, 100.9), pvi(120.0, 100.85), pvi(200.0, 102.0)]);
        p.save_profile_views(&[crate::pview::ProfileView::new("V1", "Main Road", [1000.0, 2000.0])]).unwrap();
        let h = run(&p, "FG");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        assert_eq!(h.undo, [undo_cmd(CMD)]);
        let rec = reloaded(&p).profile_issues("Main Road");
        assert_eq!(rec.len(), 1);
        let rec = &rec[0];
        assert_eq!((rec.alignment.as_str(), rec.profile.as_str()), ("Main Road", "FG"));
        let kinds: Vec<(usize, String, String)> = rec.issues.iter().map(|i| (i.number, i.station_text(), i.note.clone())).collect();
        assert_eq!(kinds[0], (1, "0+100.00 - 0+120.00".to_string(), "Grade 0.25 % below the 0.35 % floor".to_string()));
        assert!(kinds.iter().any(|(_, s, n)| s == "0+120.00" && n == "Low point with no catch basin: water ponds"), "{kinds:?}");
        assert!(!kinds.iter().any(|(_, _, n)| n.contains("ground")), "the distance from the ground is not an issue: {kinds:?}");
        let numbers: Vec<usize> = rec.issues.iter().map(|i| i.number).collect();
        assert_eq!(numbers, (1..=numbers.len()).collect::<Vec<_>>());
        let stations: Vec<f64> = rec.issues.iter().map(|i| i.station).collect();
        assert!(stations.windows(2).all(|w| w[0] <= w[1]), "{stations:?}");
        // The quick readout: counts by rule, to fix and to review, in the
        // closing message and on the command line before the list.
        let readout = pissue::summary(&rec.issues);
        assert_eq!(readout, "2 issues: 2 to fix (1 grade, 1 ponding); 0 to review");
        assert!(h.infos.iter().any(|m| m.contains(&readout)), "{:?}", h.infos);
        let at = h.infos.iter().position(|m| m.trim() == readout).expect("the readout is printed");
        assert!(h.infos[at + 1].contains("0+100.00 - 0+120.00"), "{:?}", h.infos);
        // After the issues: the low points, then the ground fit as information.
        assert_eq!(h.infos[at + 3].trim(), "Low points: 0 of 1 low point is at a catch basin; 1 has none (water ponds there).", "{:?}", h.infos);
        assert_eq!(h.infos[at + 4].trim(), "For information, not issues (the design fills or cuts whatever drainage takes):", "{:?}", h.infos);
        assert_eq!(h.infos[at + 5].trim(), "Design is 350 mm below ground at 0+120.00 (farthest between 0+080.00 and 0+185.00)", "{:?}", h.infos);
        assert_eq!(h.interactive, 1, "the table pick is asked for");

        // Markers: one circle and number per issue, at (station, design
        // elevation) in the view, the circle sitting on the line.
        let c = circles(&h);
        assert_eq!(c.len(), rec.issues.len());
        let v = crate::pview::ProfileView::new("V1", "Main Road", [1000.0, 2000.0]);
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let profiles = p.profiles("Main Road");
        let frame = crate::pview::Frame::new(&a, &profiles, &v);
        let (x1, y1) = frame.xy(&v, 110.0, 100.875);
        let set = p.label_set_for("Main Road");
        let hgt = v.text_height_or(set.text_height);
        let r1 = pissue::marker_radius(1, hgt);
        assert_eq!(c[0], (x1, y1 + r1, r1), "{c:?}");
        let texts = issue_texts(&h);
        assert_eq!(texts, (1..=rec.issues.len()).map(|n| n.to_string()).collect::<Vec<_>>());
        let yellow = h.doc.entities().filter(|e| e.common().layer == LAYER_PROF_ISSUE).all(|e| e.common().color == ocs_plugin_api::host::codec::types::Color::from_index(2));
        assert!(yellow);
        // A short label with a leader beside each marker, on its own layer.
        let (labels, leaders) = label_texts(&h);
        assert_eq!((labels.len(), leaders), (rec.issues.len(), rec.issues.len()), "{labels:?}");
        assert_eq!(labels[0], "1: Grade 0.25 % < 0.35 % floor");
        assert!(labels.iter().any(|t| t.ends_with(": Low point, no CB: ponds")), "{labels:?}");
        let report = std::fs::read_to_string(p.dir.join("reports").join(format!("{}_FG_check.txt", project::file_stem("Main Road")))).unwrap();
        assert!(report.contains("  1  0+100.00 - 0+120.00    Grade 0.25 % below the 0.35 % floor"), "{report}");
        assert!(report.ends_with("\nFor information, not issues (the design fills or cuts whatever drainage takes):\n  Design is 350 mm below ground at 0+120.00 (farthest between 0+080.00 and 0+185.00)\n"), "{report}");
        assert!(report.contains(&format!("\n\n{readout}\n  1  ")), "{report}");

        // The pick dispatches TABLE=, which draws the table and records it.
        let mut host = TestHost::new();
        let mut pick = PickIssueTable { line: format!("{CMD} FG ALIGN=Main_Road") };
        assert!(matches!(pick.on_enter(), CommandStep::Done));
        let line = match pick.on_point([10.0, 20.0, 0.0]) {
            CommandStep::Dispatch(l) => l,
            s => panic!("{s:?}"),
        };
        assert_eq!(line, "RD_PROFSPECCHECK FG ALIGN=Main_Road TABLE=10:20");
        with_config(&p, || prof_spec_check(&mut host, line.strip_prefix("RD_PROFSPECCHECK ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let table_texts = issue_texts(&host);
        assert_eq!(table_texts[0], "Profile Check: FG (Main Road)");
        assert!(table_texts.iter().any(|t| t == "Low point with no catch basin: water ponds"), "{table_texts:?}");
        assert_eq!(reloaded(&p).profile_issues("Main Road")[0].table, Some([10.0, 20.0]));
        let corner = host.doc.entities().find_map(|e| match e {
            EntityType::Line(l) if l.common.layer == LAYER_PROF_ISSUE => Some((l.start.x, l.start.y)),
            _ => None,
        });
        assert_eq!(corner, Some((10.0, 20.0)));

        // A rerun on the same drawing (markers and table drawn) replaces
        // both: the fixed profile has fewer issues, the table is redrawn in
        // place with no pick, and nothing is doubled.
        let mut host = TestHost::new();
        with_config(&p, || prof_spec_check(&mut host, "FG"));
        with_config(&p, || prof_spec_check(&mut host, "FG TABLE=10:20"));
        let before = host.doc.entities().count();
        // On the 1 % ground, only a needless PVI at 100 is left.
        save_design(&p, "FG", vec![pvi(0.0, 100.0), pvi(100.0, 101.0), pvi(200.0, 102.0)]);
        with_config(&p, || prof_spec_check(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let rec = reloaded(&p).profile_issues("Main Road");
        assert_eq!(rec[0].issues.len(), 1, "{:?}", rec[0].issues);
        assert!(rec[0].issues[0].note.starts_with("PVI on the line from 0.00 to 200.00"), "{:?}", rec[0].issues);
        assert_eq!(rec[0].table, Some([10.0, 20.0]), "the table's corner is kept");
        assert!(host.doc.entities().count() < before);
        assert_eq!(circles(&host).len(), 1);
        assert_eq!(label_texts(&host), (vec!["1: PVI not needed (on the line)".to_string()], 1), "the labels are replaced, not doubled");
        let texts = issue_texts(&host);
        assert_eq!(texts.iter().filter(|t| t.starts_with("Profile Check:")).count(), 1, "{texts:?}");
        assert!(!texts.iter().any(|t| t == "Low point with no catch basin: water ponds"), "{texts:?}");
        assert!(host.infos.last().unwrap().contains("table at 10, 20"), "{:?}", host.infos);

        // AT= draws the table at once with no pick; NOTABLE asks for none.
        let mut host = TestHost::new();
        with_config(&p, || prof_spec_check(&mut host, "FG AT=5,6"));
        assert_eq!(host.interactive, 0);
        assert_eq!(reloaded(&p).profile_issues("Main Road")[0].table, Some([5.0, 6.0]));
        let mut host = TestHost::new();
        with_config(&p, || prof_spec_check(&mut host, "FG NOTABLE"));
        assert_eq!(host.interactive, 0);

        // CLEAR: record, markers and table go.
        let mut host = TestHost::new();
        with_config(&p, || prof_spec_check(&mut host, "FG AT=5,6"));
        with_config(&p, || prof_spec_check(&mut host, "FG CLEAR"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(reloaded(&p).profile_issues("Main Road").is_empty());
        assert!(host.doc.entities().all(|e| e.common().layer != LAYER_PROF_ISSUE && e.common().layer != LAYER_PROF_ISSUE_TXT));
        assert_eq!(host.undo.len(), 2, "one undo group per run: {:?}", host.undo);
        assert!(host.infos.last().unwrap().contains("check cleared"));
        // TABLE= with no check stored is refused.
        with_config(&p, || prof_spec_check(&mut host, "FG TABLE=1,2"));
        assert!(host.errors.last().unwrap().contains("no check stored"), "{:?}", host.errors);
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// A clean profile after a failing one takes the old markers and table
    /// away; a profile that is not there, or the ground itself, is refused.
    #[test]
    fn a_clean_rerun_removes_old_marks_and_refusals_change_nothing() {
        let p = hunt_project("spec-rerun", 100.0, false, 100.0);
        ground(&p, "EG", 100.0, 100.0);
        save_design(&p, "FG", vec![pvi(0.0, 100.5), pvi(50.0, 100.0), pvi(100.0, 101.0)]);
        p.save_profile_views(&[crate::pview::ProfileView::new("V1", "Main Road", [0.0, 0.0])]).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || prof_spec_check(&mut host, "FG AT=1,2"));
        assert!(!circles(&host).is_empty());
        save_design(&p, "FG", vec![pvi(0.0, 100.0), pvi(100.0, 101.0)]);
        with_config(&p, || prof_spec_check(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.doc.entities().all(|e| e.common().layer != LAYER_PROF_ISSUE));
        assert!(reloaded(&p).profile_issues("Main Road").is_empty());

        let h = run(&p, "Nope");
        assert!(!h.errors.is_empty());
        let h = run(&p, "EG");
        assert!(h.errors.last().unwrap().contains("ground profile"), "{:?}", h.errors);
        let h = run(&p, "FG EG=Nope");
        assert!(!h.errors.is_empty());
        let h = run(&p, "FG CB=99");
        assert!(h.errors.last().unwrap().contains("No catch basin points"), "{:?}", h.errors);
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    fn dialog_project(tag: &str) -> Project {
        let p = hunt_project(tag, 100.0, false, 100.0);
        ground(&p, "EG", 100.0, 100.0);
        save_design(&p, "FG", vec![pvi(0.0, 100.5), pvi(50.0, 100.0), pvi(100.0, 101.0)]);
        save_design(&p, "Clean", vec![pvi(0.0, 100.0), pvi(100.0, 101.0)]);
        p
    }

    fn values(profile: usize, eg: usize, cb: usize, value: &str, bow: usize, rolled: bool, walk: &str, spacing: &str) -> std::collections::HashMap<String, DialogValue> {
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: profile, text: String::new() });
        v.insert("eg".to_string(), DialogValue::Choice { index: eg, text: String::new() });
        v.insert("cb".to_string(), DialogValue::Choice { index: cb, text: String::new() });
        v.insert("value".to_string(), DialogValue::Text(value.into()));
        v.insert("bow".to_string(), DialogValue::Choice { index: bow, text: String::new() });
        v.insert("curb".to_string(), DialogValue::Choice { index: usize::from(rolled), text: String::new() });
        v.insert("walk".to_string(), DialogValue::Text(walk.into()));
        v.insert("spacing".to_string(), DialogValue::Text(spacing.into()));
        v
    }

    /// The dialog: OK runs the check and shows the issues; its OK asks for
    /// the pick, which dispatches the line with AT=; Enter dispatches it
    /// with NOTABLE. A clean profile dispatches NOTABLE at once. Cancel
    /// writes nothing.
    #[test]
    fn the_dialog_checks_then_picks_then_dispatches() {
        let p = dialog_project("spec-dialog");
        let mut d = SpecDialog::from_project(&p).unwrap();
        assert_eq!(d.designs, [("Main Road".to_string(), "Clean".to_string()), ("Main Road".into(), "FG".into())]);
        assert_eq!(d.prompt(), "RD_PROFSPECCHECK  Profile spec check:");
        assert!(d.modal_dialog().is_some());
        // FG with the defaults: issues found, the second step shows them.
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values(1, 0, 0, "", 0, false, "1.5", "5"))), CommandStep::NeedPoint));
        assert_eq!(d.error, None);
        assert_eq!(d.prompt(), "RD_PROFSPECCHECK  Check results:");
        let step2 = d.modal_dialog().expect("the results dialog");
        assert!(format!("{step2:?}").contains("Pick Table Corner"), "{step2:?}");
        assert!(format!("{step2:?}").contains("water ponds"), "{step2:?}");
        assert!(format!("{step2:?}").contains(" to fix ("), "the readout heads the results: {step2:?}");
        assert!(reloaded(&p).profile_issues("Main Road").is_empty(), "the dialog's own check writes nothing");
        // OK: the pick.
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert_eq!(d.prompt(), "RD_PROFSPECCHECK  Pick the table location, Enter for no table:");
        match d.on_point([3.0, 4.0, 0.0]) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_PROFSPECCHECK FG ALIGN=Main_Road AT=3:4"),
            s => panic!("{s:?}"),
        }
        // Enter at the pick: NOTABLE.
        let mut d = SpecDialog::from_project(&p).unwrap();
        d.on_dialog_response(DialogResponse::Submitted(values(1, 1, 0, "", 0, false, "1.5", "2")));
        d.on_dialog_response(DialogResponse::Submitted(Default::default()));
        match d.on_enter() {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_PROFSPECCHECK FG ALIGN=Main_Road EG=EG SPACING=2 NOTABLE"),
            s => panic!("{s:?}"),
        }
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // A clean profile: no pick, NOTABLE at once (old markers go).
        let mut d = SpecDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values(0, 0, 0, "", 0, false, "1.5", "5"))), CommandStep::NeedPoint));
        let step2 = format!("{:?}", d.modal_dialog().unwrap());
        assert!(step2.contains("no issues") && !step2.contains("Pick Table Corner"), "{step2}");
        // Nothing to remove: the button is Close (ux review P3-2).
        assert_eq!(d.modal_dialog().unwrap().submit_label, "Close", "{step2}");
        match d.on_dialog_response(DialogResponse::Submitted(Default::default())) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_PROFSPECCHECK Clean ALIGN=Main_Road NOTABLE"),
            s => panic!("{s:?}"),
        }
        // With an earlier check's markers on record, the clean page's
        // button says it removes them.
        p.save_profile_issues(&crate::pissue::IssueRecord { alignment: "Main Road".into(), profile: "Clean".into(), against: String::new(), issues: Vec::new(), table: None }).unwrap();
        let mut d = SpecDialog::from_project(&p).unwrap();
        d.on_dialog_response(DialogResponse::Submitted(values(0, 0, 0, "", 0, false, "1.5", "5")));
        let step2 = d.modal_dialog().unwrap();
        assert_eq!(step2.submit_label, "Remove Old Markers");
        assert!(format!("{step2:?}").contains("from an earlier check are removed"));
        // Cancel at either step: done, nothing written.
        let mut d = SpecDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// Bad values reopen the dialog with the message; the line carries BOW,
    /// curb, walk and catch basins as the designer's does.
    #[test]
    fn the_dialog_refuses_and_carries_options() {
        let p = dialog_project("spec-dialog-opts");
        save_design(&p, "BOW", vec![pvi(0.0, 100.3), pvi(100.0, 101.3)]);
        p.save_points(&PointStore { points: vec![CogoPoint { number: 7, name: None, northing: 50.0, easting: 2.0, elevation: Some(100.0), desc: "CB".into(), layer: None }], ..Default::default() }).unwrap();
        let mut d = SpecDialog::from_project(&p).unwrap();
        let fg = d.designs.iter().position(|(_, n)| n == "FG").unwrap();
        for (vals, msg) in [
            (values(fg, 0, 0, "1", 0, false, "1.5", "5"), "not used with no catch basins"),
            (values(fg, 0, 1, "", 0, false, "1.5", "5"), "Give the catch basins' point numbers"),
            (values(fg, 0, 1, "99", 0, false, "1.5", "5"), "no such points"),
            (values(fg, 0, 2, "Nope", 0, false, "1.5", "5"), "No point group"),
            (values(fg, 0, 0, "", 0, true, "1.5", "5"), "goes with a back-of-walk profile"),
            (values(fg, 0, 0, "", 0, false, "x", "5"), "WALK=x"),
            (values(fg, 0, 0, "", 0, false, "1.5", "-1"), "SPACING=-1"),
        ] {
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(vals)), CommandStep::NeedPoint));
            assert!(d.error.as_deref().is_some_and(|e| e.contains(msg)), "{msg}: {:?}", d.error);
            assert!(d.result.is_none() && d.modal_dialog().is_some());
        }
        // Everything on: FG against EG, CB 7, BOW with a rolled curb, 2 m walk.
        let bow_i = d.bows.iter().position(|b| b == "BOW").unwrap() + 1;
        d.on_dialog_response(DialogResponse::Submitted(values(fg, 0, 1, "7", bow_i, true, "2", "0")));
        assert_eq!(d.error, None);
        let (line, issues, info) = d.result.clone().expect("the results step");
        assert_eq!(line, "RD_PROFSPECCHECK FG ALIGN=Main_Road CB=7 BOW=BOW CURB=ROLLED WALK=2 SPACING=0");
        assert!(issues.iter().any(|i| i.note.starts_with("Back of walk")), "{issues:?}");
        assert!(!issues.iter().any(|i| i.note.contains("water ponds")), "the sag at the catch basin is fine: {issues:?}");
        // The results say how many low points sit at catch basins, and
        // the dialog shows it.
        assert_eq!(info[0], "Low points: The 1 low point is at a catch basin.", "{info:?}");
        let shown = d.modal_dialog().unwrap();
        assert!(format!("{shown:?}").contains("Low points: The 1 low point is at a catch basin."), "{shown:?}");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }
}
