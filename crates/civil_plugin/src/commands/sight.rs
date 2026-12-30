//! `RD_SIGHTDIST`: continuous sight distance at stations along an
//! alignment's profile, optionally against a surface, written as a table
//! and a CSV.

use super::*;
use civil_engine::sight::{sight_distances, SightDirection, SightOptions, SightRow};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_SIGHTDIST`'s arguments as the typed form reads them.
#[derive(Debug, PartialEq)]
struct SightArgs {
    /// The alignment as typed (first word, or `ALIGN=`).
    align: String,
    /// The profile as typed (the rest of the line).
    profile: String,
    surface: Option<String>,
    eye: f64,
    object: f64,
    step: f64,
    required: Option<f64>,
    /// The typed `MAX`; `None` is the 1000 m default.
    max: Option<f64>,
    /// Displayed stations.
    from: Option<f64>,
    to: Option<f64>,
    dir: SightDirection,
}

/// A positive, finite number for `k`.
fn positive(k: &str, v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a number above 0"))
}

/// `args` as `RD_SIGHTDIST` reads them. Shared with [`SightDialog`], so its
/// line reads as the typed form does.
fn sight_args(args: &str) -> Result<SightArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_SIGHTDIST takes names, not a picked object".into());
    }
    let (mut align_opt, mut surface, mut eye, mut object, mut step, mut required, mut max) = (None, None, None, None, None, None, None);
    let (mut from, mut to, mut dir) = (None, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "ALIGN" | "ALIGNMENT" => align_opt = Some(v.clone()),
            "SURFACE" => {
                if v.trim().is_empty() {
                    return Err("SURF= needs a surface name (leave it out to check the profile only)".into());
                }
                surface = Some(v.clone());
            }
            "EYE" => eye = Some(positive(k, v)?),
            "OBJECT" => object = Some(positive(k, v)?),
            "STEP" => step = Some(positive(k, v)?),
            "REQUIRED" => required = Some(positive(k, v)?),
            "MAX" => max = Some(positive(k, v)?),
            "FROM" => from = Some(parse_station(v).map_err(|e| format!("{k}: {e}"))?),
            "TO" => to = Some(parse_station(v).map_err(|e| format!("{k}: {e}"))?),
            "DIR" => {
                dir = Some(match v.to_ascii_uppercase().as_str() {
                    "AHEAD" => SightDirection::Ahead,
                    "BACK" => SightDirection::Back,
                    _ => return Err(format!("DIR={v}: write AHEAD or BACK")),
                })
            }
            _ => return Err(format!("Unknown option '{k}' (ALIGN, SURFACE, EYE, OBJECT, STEP, REQUIRED, MAX, FROM, TO, DIR)")),
        }
    }
    let (align, profile) = match align_opt {
        // ALIGN= leaves the whole rest for the profile's name.
        Some(a) => (a, rest),
        None => match rest.split_once(char::is_whitespace) {
            Some((a, p)) => (a.to_owned(), p.trim().to_owned()),
            None => {
                return Err("Name the alignment and the profile: RD_SIGHTDIST <alignment> <profile> ...".into());
            }
        },
    };
    if align.trim().is_empty() {
        return Err("Name the alignment before the profile".into());
    }
    if profile.trim().is_empty() {
        return Err("Name the profile after the alignment".into());
    }
    Ok(SightArgs {
        align,
        profile,
        surface,
        eye: eye.unwrap_or(1.08),
        object: object.unwrap_or(0.60),
        step: step.unwrap_or(20.0),
        required,
        max,
        from,
        to,
        dir: dir.unwrap_or(SightDirection::Ahead),
    })
}

/// The farthest distance the scan may reach: `MAX` (1000 m by default),
/// raised to `REQUIRED` so that a required distance is always measured.
fn effective_max(a: &SightArgs) -> f64 {
    a.max.unwrap_or(1000.0).max(a.required.unwrap_or(0.0))
}

/// `RD_SIGHTDIST <alignment> <profile> [SURFACE=<surface>] [EYE=1.08]
/// [OBJECT=0.60] [STEP=20] [REQUIRED=<m>] [MAX=1000] [FROM=<sta>]
/// [TO=<sta>] [DIR=AHEAD|BACK]` (`ALIGN=` names the alignment instead of
/// the first word): at each station, how far the road stays continuously
/// in view from eye height over the profile to object height over the
/// profile, over the profile and, with SURFACE, over the terrain along the
/// straight plan line between the two points (so a horizontal curve cuts
/// the line across its inside). Distances are found on a 1 m grid by
/// scanning out from the eye and stopping at the first point that does not
/// clear, and at MAX metres (raised to REQUIRED when that is larger). A
/// distance that reaches the alignment's or profile's end without being
/// blocked is marked `to end`, and one that reaches MAX is marked `max`;
/// neither is counted as below REQUIRED. With
/// SURFACE, name the finished ground: existing ground above the profile in
/// a cut blocks the line. The table is
/// printed and written to `reports/<alignment>_<profile>_SightDistance.csv`,
/// and stations under REQUIRED are listed again. No drawing changes.
pub fn sight_dist(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match SightDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no profiles. Make one with RD_PROFILESURF or RD_PVI.", p.name)),
            };
        }
        run_sight(host, &p, &sight_args(args)?)
    });
}

/// The typed [`sight_dist`], on `p` (the dialog's checks use it too).
fn run_sight(host: &mut dyn HostApi, p: &Project, a: &SightArgs) -> Result<(), String> {
    let pr = find_profile(p, &a.profile, Some(&a.align))?;
    let align = load(host, &pr.alignment)?;
    let prof = pr.profile().map_err(|e| e.to_string())?;
    let surface = a.surface.as_deref().map(|n| p.surface(n)).transpose()?;
    let opts = SightOptions {
        eye: a.eye,
        object: a.object,
        step: a.step,
        from: a.from.map(|s| align.station_to_internal(s)),
        to: a.to.map(|s| align.station_to_internal(s)),
        dir: a.dir,
        max: effective_max(a),
    };
    let rows = sight_distances(&align, &prof, surface.as_ref().map(|s| &s.tin), &opts).map_err(|e| e.to_string())?;
    let (lines, csv) = sight_texts(&rows, &align, a);
    for line in lines {
        host.push_output(&line);
    }
    let path = p.dir.join("reports").join(format!("{}_{}_SightDistance.csv", project::file_stem(&pr.alignment), project::file_stem(&pr.name)));
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    let html = crate::rptout::html_beside(&path, &csv, &format!("Sight Distance — {} / {}", pr.alignment, pr.name), &p.name)?;
    host.push_output(&format!("  HTML: {}", html.display()));
    let below = below_count(&rows, a.required);
    let against = surface.as_ref().map(|s| format!(" against surface '{}'", s.name)).unwrap_or_default();
    let away = match a.dir {
        SightDirection::Ahead => "ahead",
        SightDirection::Back => "back",
    };
    let under = match a.required {
        Some(req) => format!(", {below} under {req:.1} m"),
        None => String::new(),
    };
    host.push_info(&format!(
        "Civil-OCS: sight distance of '{}' on '{}' ({away}, eye {:.2} m, object {:.2} m, every {:.1} m{against}): {}{under}; written to {}.",
        pr.name,
        pr.alignment,
        a.eye,
        a.object,
        a.step,
        plural(rows.iter().filter(|r| r.distance.is_some()).count(), "station"),
        path.display()
    ));
    Ok(())
}

/// Whether `r` is under `required`. A distance that runs to the data's end
/// or to MAX is not: the road beyond it was never seen, rather than
/// blocked.
fn is_below(r: &SightRow, required: f64) -> bool {
    !r.to_end && !r.at_max && matches!(r.distance, Some(d) if d < required)
}

/// How many of `rows` are under `required` (see [`is_below`]).
fn below_count(rows: &[SightRow], required: Option<f64>) -> usize {
    required.map_or(0, |req| rows.iter().filter(|r| is_below(r, req)).count())
}

/// The history table and the CSV text for `rows`. Stations are written in
/// the alignment's displayed stations.
fn sight_texts(rows: &[SightRow], align: &Alignment, a: &SightArgs) -> (Vec<String>, String) {
    let sta = |s: f64| draw::format_station(align.internal_to_station(s), 2);
    let mut lines = vec![
        format!("  {}  eye {:.2} m, object {:.2} m, {}", if a.surface.is_some() { "profile and surface" } else { "profile" }, a.eye, a.object, match a.dir {
            SightDirection::Ahead => "ahead",
            SightDirection::Back => "back",
        }),
        format!("  {:<12} {:>8} {:>9}  {}", "Station", "Sight", "Required", "Status"),
    ];
    let mut csv = String::from("Station,SightDistance,Required,Status\n");
    let mut below = Vec::new();
    for r in rows {
        let station = sta(r.station);
        let (distance, status) = match r.distance {
            Some(d) => {
                // The data's end and MAX are not view limits, so they win
                // over ok/below: the road beyond them was never checked.
                let status = if r.to_end {
                    "to end"
                } else if r.at_max {
                    "max"
                } else {
                    match a.required {
                        Some(req) if d < req => "below",
                        Some(_) => "ok",
                        None => "",
                    }
                };
                if status == "below" {
                    below.push(format!("    {station}  {d:.1}"));
                }
                (format!("{d:.1}"), status.to_owned())
            }
            None => (String::new(), "no profile".into()),
        };
        let required = a.required.map(|req| format!("{req:.1}")).unwrap_or_default();
        lines.push(format!("  {:<12} {:>8} {:>9}  {status}", station, distance, required));
        // The CSV file keeps its millimetres; the table reads as shown.
        csv += &format!("{},{distance},{required},{status}\n", draw::format_station(align.internal_to_station(r.station), 3));
    }
    if let Some(req) = a.required {
        lines.push(format!("  Below required ({req:.1} m):"));
        if below.is_empty() {
            lines.push("    none".into());
        } else {
            lines.extend(below);
        }
    }
    (lines, csv)
}

/// The bare `RD_SIGHTDIST` dialog: the profile, the surface (or None), and
/// the options, filled with their defaults. OK builds the typed line, reads
/// it back through [`sight_args`] and dispatches it when it reads as chosen;
/// Cancel changes nothing. Nothing is picked here.
struct SightDialog {
    /// Every profile as (alignment, name, design).
    profiles: Vec<(String, String, bool)>,
    surfaces: Vec<String>,
    /// Index into `profiles`.
    profile: usize,
    /// 0 is no surface, then `surfaces`.
    surface: usize,
    eye: String,
    object: String,
    step: String,
    max: String,
    required: String,
    from: String,
    to: String,
    /// 0 ahead, 1 back.
    back: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfLockDialog`).
    closed: bool,
}

/// The direction choices of [`SightDialog`], in its field's order.
const DIRECTIONS: [&str; 2] = ["Ahead", "Back"];

impl SightDialog {
    fn new(profiles: Vec<(String, String, bool)>, surfaces: Vec<String>) -> Self {
        let profile = profiles.iter().position(|p| p.2).unwrap_or(0);
        Self {
            profiles,
            surfaces,
            profile,
            surface: 0,
            eye: "1.08".into(),
            object: "0.60".into(),
            step: "20".into(),
            max: "1000".into(),
            required: String::new(),
            from: String::new(),
            to: String::new(),
            back: false,
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no profiles.
    fn from_project(p: &Project) -> Option<Self> {
        let profiles: Vec<(String, String, bool)> = p
            .alignments()
            .into_iter()
            .filter_map(|d| d.name)
            .flat_map(|a| p.profiles(&a).into_iter().map(move |f| (a.clone(), f.name, f.source == civil_engine::profile::Source::Layout)))
            .collect();
        if profiles.is_empty() {
            return None;
        }
        let surfaces = p.surfaces().into_iter().map(|s| s.name).collect();
        Some(Self::new(profiles, surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Sight Distance").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let profiles = self.profiles.iter().map(|(a, n, _)| format!("{n} (on {a})")).collect();
        let surfaces = std::iter::once("None: profile only".to_owned()).chain(self.surfaces.iter().cloned()).collect();
        // One help line, then plain labels with their units (batch 9).
        d.with_control(DialogControl::InfoText {
            text: "At each station, how far the road stays in view over the profile and, with a surface, the finished ground.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile".into(), options: profiles, default_index: self.profile })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface (finished ground)".into(), options: surfaces, default_index: self.surface })
        .with_control(DialogControl::Text { id: "eye".into(), label: "Eye height (m)".into(), default: self.eye.clone() })
        .with_control(DialogControl::Text { id: "object".into(), label: "Object height (m)".into(), default: self.object.clone() })
        .with_control(DialogControl::Text { id: "step".into(), label: "Check every (m)".into(), default: self.step.clone() })
        .with_control(DialogControl::Text { id: "max".into(), label: "Farthest distance checked (m)".into(), default: self.max.clone() })
        .with_control(DialogControl::Text { id: "required".into(), label: "Required distance (m, blank: not checked)".into(), default: self.required.clone() })
        .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start)".into(), default: self.from.clone() })
        .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end)".into(), default: self.to.clone() })
        .with_control(DialogControl::Choice { id: "dir".into(), label: "Direction".into(), options: DIRECTIONS.iter().map(|s| s.to_string()).collect(), default_index: self.back as usize })
        .submit_label("Check")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.profile = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index <= self.surfaces.len() {
                self.surface = *index;
            }
        }
        for (id, field) in [
            ("eye", &mut self.eye),
            ("object", &mut self.object),
            ("step", &mut self.step),
            ("max", &mut self.max),
            ("required", &mut self.required),
            ("from", &mut self.from),
            ("to", &mut self.to),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("dir") {
            self.back = *index == 1;
        }
        let (align, name, _) = &self.profiles[self.profile];
        // The line reads the alignment as its first word and the profile as
        // the rest; both must survive that reading.
        let token = carried_token(align).ok_or_else(|| format!("'{align}': the typed line can't carry this alignment's name"))?;
        if let Some(e) = rest_name_refusal("profile", name) {
            return Err(e);
        }
        let mut line = format!("RD_SIGHTDIST {token} {name}");
        if self.surface > 0 {
            let chosen = &self.surfaces[self.surface - 1];
            let s = carried_token(chosen).ok_or_else(|| format!("'{chosen}': the typed line can't carry this surface's name"))?;
            line += &format!(" SURFACE={s}");
        }
        line += &format!(" EYE={} OBJECT={} STEP={} MAX={}", self.eye, self.object, self.step, self.max);
        if !self.required.is_empty() {
            line += &format!(" REQUIRED={}", self.required);
        }
        if !self.from.is_empty() {
            line += &format!(" FROM={}", self.from);
        }
        if !self.to.is_empty() {
            line += &format!(" TO={}", self.to);
        }
        line += &format!(" DIR={}", if self.back { "BACK" } else { "AHEAD" });
        // The typed form's own reading of the line OK would dispatch.
        let read = sight_args(line.strip_prefix("RD_SIGHTDIST ").unwrap())?;
        let aligns: Vec<&str> = self.profiles.iter().map(|(a, _, _)| a.as_str()).collect();
        if find_named(&aligns, &read.align).map(|i| aligns[i]) != Some(align.as_str()) {
            return Err(format!("the typed line '{line}' would read another alignment"));
        }
        if read.profile != *name {
            return Err(format!("the typed line '{line}' would read another profile"));
        }
        if let Some(s) = &read.surface {
            let names: Vec<&str> = self.surfaces.iter().map(|s| s.as_str()).collect();
            if find_named(&names, s) != Some(self.surface - 1) {
                return Err(format!("the typed line '{line}' would read another surface"));
            }
        }
        Ok(line)
    }
}

impl InteractiveCommand for SightDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SIGHTDIST  {e}. Fix the values:"),
            None => "RD_SIGHTDIST  Sight distance:".into(),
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

    fn parse(s: &str) -> SightArgs {
        sight_args(s).unwrap()
    }

    #[test]
    fn arguments_read_the_signature() {
        let a = parse("Main_Road Design SURFACE=EG EYE=2 OBJECT=0.5 STEP=10 REQUIRED=150 MAX=500 FROM=1+000 TO=1+500 DIR=BACK");
        assert_eq!(a.align, "Main_Road");
        assert_eq!(a.profile, "Design");
        assert_eq!(a.surface.as_deref(), Some("EG"));
        assert_eq!((a.eye, a.object, a.step, a.required, a.max), (2.0, 0.5, 10.0, Some(150.0), Some(500.0)));
        assert_eq!((a.from, a.to), (Some(1000.0), Some(1500.0)));
        assert_eq!(a.dir, SightDirection::Back);
        // Defaults, and a profile name of several words.
        let a = parse("Main_Road Main Road Design");
        assert_eq!((a.align.as_str(), a.profile.as_str()), ("Main_Road", "Main Road Design"));
        assert_eq!((a.eye, a.object, a.step, a.required, a.max, a.dir), (1.08, 0.60, 20.0, None, None, SightDirection::Ahead));
        // ALIGN= leaves the whole rest for the profile.
        let a = parse("Main Road Design ALIGN=Main_Road");
        assert_eq!((a.align.as_str(), a.profile.as_str()), ("Main_Road", "Main Road Design"));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for s in [
            "",
            "Main_Road",
            "Main_Road Design EYE=0",
            "Main_Road Design OBJECT=-1",
            "Main_Road Design STEP=0",
            "Main_Road Design REQUIRED=0",
            "Main_Road Design MAX=0",
            "Main_Road Design MAX=-5",
            "Main_Road Design FROM=x",
            "Main_Road Design DIR=SIDEWAYS",
            "Main_Road Design SURFACE=",
            "Main_Road Design BOGUS=1",
            "Main_Road Design #2A",
        ] {
            assert!(sight_args(s).is_err(), "{s:?}");
        }
    }

    fn rows() -> Vec<SightRow> {
        vec![
            SightRow { station: 0.0, distance: Some(180.0), to_end: false, at_max: false },
            SightRow { station: 20.0, distance: Some(200.0), to_end: false, at_max: false },
            SightRow { station: 40.0, distance: None, to_end: false, at_max: false },
        ]
    }

    fn straight() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn the_table_lists_stations_below_required() {
        let mut a = parse("Main_Road Design REQUIRED=200");
        a.surface = None;
        let (lines, csv) = sight_texts(&rows(), &straight(), &a);
        assert!(lines[0].contains("profile"), "{lines:?}");
        assert_eq!(lines[2], "  0+000.00        180.0     200.0  below");
        assert_eq!(lines[3], "  0+020.00        200.0     200.0  ok");
        assert!(lines[4].starts_with("  0+040.00") && lines[4].ends_with("no profile"), "{:?}", lines[4]);
        assert!(lines.iter().any(|l| l.contains("Below required (200.0 m):")));
        assert!(lines.iter().any(|l| l.trim() == "0+000.00  180.0"));
        assert_eq!(csv, "Station,SightDistance,Required,Status\n0+000.000,180.0,200.0,below\n0+020.000,200.0,200.0,ok\n0+040.000,,200.0,no profile\n");
    }

    #[test]
    fn a_distance_that_runs_to_the_end_is_not_below() {
        let a = parse("Main_Road Design REQUIRED=200");
        let mut rows = rows();
        rows.push(SightRow { station: 60.0, distance: Some(150.0), to_end: true, at_max: false });
        let (lines, csv) = sight_texts(&rows, &straight(), &a);
        assert!(lines[5].starts_with("  0+060.00        150.0") && lines[5].ends_with("to end"), "{:?}", lines[5]);
        // Only the blocked station is under REQUIRED; the end run is not.
        assert_eq!(below_count(&rows, Some(200.0)), 1);
        let list: Vec<&str> = lines.iter().skip_while(|l| !l.contains("Below required")).skip(1).map(|s| s.as_str()).collect();
        assert_eq!(list, ["    0+000.00  180.0"]);
        assert!(csv.contains("0+060.000,150.0,200.0,to end"), "{csv}");
        // Without REQUIRED, an end run is still shown as such.
        let a = parse("Main_Road Design");
        let (lines, csv) = sight_texts(&rows, &straight(), &a);
        assert!(lines[5].starts_with("  0+060.00        150.0") && lines[5].ends_with("to end"), "{:?}", lines[5]);
        assert!(csv.contains("0+060.000,150.0,,to end"), "{csv}");
        assert_eq!(below_count(&rows, None), 0);
    }

    #[test]
    fn a_distance_capped_by_max_is_not_below() {
        let a = parse("Main_Road Design REQUIRED=200 MAX=100");
        let mut rows = rows();
        rows.push(SightRow { station: 60.0, distance: Some(100.0), to_end: false, at_max: true });
        let (lines, csv) = sight_texts(&rows, &straight(), &a);
        assert!(lines[5].starts_with("  0+060.00        100.0") && lines[5].ends_with("max"), "{:?}", lines[5]);
        // Only the blocked station is under REQUIRED; the capped one is not.
        assert_eq!(below_count(&rows, Some(200.0)), 1);
        let list: Vec<&str> = lines.iter().skip_while(|l| !l.contains("Below required")).skip(1).map(|s| s.as_str()).collect();
        assert_eq!(list, ["    0+000.00  180.0"]);
        assert!(csv.contains("0+060.000,100.0,200.0,max"), "{csv}");
        // Without REQUIRED, a capped run is still shown as such.
        let a = parse("Main_Road Design");
        let (lines, csv) = sight_texts(&rows, &straight(), &a);
        assert!(lines[5].starts_with("  0+060.00        100.0") && lines[5].ends_with("max"), "{:?}", lines[5]);
        assert!(csv.contains("0+060.000,100.0,,max"), "{csv}");
        assert_eq!(below_count(&rows, None), 0);
    }

    #[test]
    fn required_raises_the_max_cap() {
        // MAX defaults to 1000 m; a larger REQUIRED raises the cap so the
        // required distance can be measured, and a MAX above REQUIRED is
        // not lowered.
        assert_eq!(effective_max(&parse("Main_Road Design")), 1000.0);
        assert_eq!(effective_max(&parse("Main_Road Design REQUIRED=2000")), 2000.0);
        assert_eq!(effective_max(&parse("Main_Road Design MAX=500 REQUIRED=800")), 800.0);
        assert_eq!(effective_max(&parse("Main_Road Design MAX=5000 REQUIRED=800")), 5000.0);
    }

    #[test]
    fn without_required_there_is_no_status_or_list() {
        let a = parse("Main_Road Design");
        let (lines, csv) = sight_texts(&rows(), &straight(), &a);
        assert_eq!(lines[2].trim_end(), "  0+000.00        180.0");
        assert!(!lines.iter().any(|l| l.contains("Below required")));
        assert_eq!(csv.lines().nth(1), Some("0+000.000,180.0,,"));
    }

    fn dialog() -> SightDialog {
        SightDialog::new(vec![("Main Road".into(), "Main Road Design".into(), true), ("Side".into(), "EG".into(), false)], vec!["Existing Ground".into()])
    }

    fn submit(d: &mut SightDialog, values: &[(&str, DialogValue)]) -> Result<String, String> {
        d.take(&values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    fn choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    #[test]
    fn the_dialog_builds_the_typed_line() {
        let mut d = dialog();
        let line = submit(&mut d, &[("profile", choice(0)), ("surface", choice(0))]).unwrap();
        assert_eq!(line, "RD_SIGHTDIST Main_Road Main Road Design EYE=1.08 OBJECT=0.60 STEP=20 MAX=1000 DIR=AHEAD");
        let line = submit(&mut d, &[
            ("surface", choice(1)),
            ("eye", DialogValue::Text("1.50".into())),
            ("object", DialogValue::Text("0.25".into())),
            ("step", DialogValue::Text("10".into())),
            ("max", DialogValue::Text("3000".into())),
            ("required", DialogValue::Text("160".into())),
            ("from", DialogValue::Text("1+000".into())),
            ("to", DialogValue::Text("1+200".into())),
            ("dir", choice(1)),
        ])
        .unwrap();
        assert_eq!(
            line,
            "RD_SIGHTDIST Main_Road Main Road Design SURFACE=Existing_Ground EYE=1.50 OBJECT=0.25 STEP=10 MAX=3000 REQUIRED=160 FROM=1+000 TO=1+200 DIR=BACK"
        );
        // The line reads back as the same values.
        let a = sight_args(line.strip_prefix("RD_SIGHTDIST ").unwrap()).unwrap();
        assert_eq!((a.profile.as_str(), a.eye, a.object, a.step, a.required, a.max), ("Main Road Design", 1.5, 0.25, 10.0, Some(160.0), Some(3000.0)));
        assert_eq!((a.from, a.to, a.dir), (Some(1000.0), Some(1200.0), SightDirection::Back));
        assert_eq!(effective_max(&a), 3000.0);
    }

    #[test]
    fn the_dialog_refuses_what_the_line_would_misread() {
        let mut d = dialog();
        assert!(submit(&mut d, &[("eye", DialogValue::Text("0".into()))]).is_err());
        assert!(submit(&mut d, &[("step", DialogValue::Text("x".into()))]).is_err());
        assert!(submit(&mut d, &[("required", DialogValue::Text("-5".into()))]).is_err());
        assert!(submit(&mut d, &[("max", DialogValue::Text("0".into()))]).is_err());
        // A profile name the line's rest can't carry.
        let mut d = SightDialog::new(vec![("A".into(), "Odd=Name".into(), true)], vec![]);
        assert!(submit(&mut d, &[]).is_err());
        // An alignment the first word can't carry.
        let mut d = SightDialog::new(vec![("Odd=Name".into(), "P".into(), true)], vec![]);
        assert!(submit(&mut d, &[]).is_err());
    }

}
