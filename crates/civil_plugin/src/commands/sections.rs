//! Sample line, section view and volume commands.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The typed `RD_SURFVOLUME` arguments, or a message.
struct VolumeArgs {
    base: String,
    comp: String,
    grid: Option<f64>,
    boundary: Option<String>,
    pick: bool,
    cut: f64,
    fill: f64,
    /// The options as typed, for the line that follows a boundary pick.
    opts: Vec<(String, String)>,
}

/// `args` as `RD_SURFVOLUME` reads them. Shared with [`SurfVolumeDialog`],
/// so its line reads back as the typed form does.
fn volume_args(args: &str) -> Result<VolumeArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let names: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
    let usage = "Usage: RD_SURFVOLUME <base> <comparison> [GRID=<m>] [BOUNDARY=#<handle>|PICK] [CUT=<factor>] [FILL=<factor>] (spaces in names as _)";
    let [base, comp] = names.as_slice() else {
        return Err(usage.into());
    };
    let (mut grid, mut boundary, mut pick, mut cut_f, mut fill_f) = (None::<f64>, hex, false, 1.0, 1.0);
    let factor = |k: &str, v: &str| v.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0).ok_or_else(|| format!("{k}={v}: needs a factor of 0 or more"));
    for (k, v) in &opts {
        match k.as_str() {
            "GRID" => grid = Some(v.parse().ok().filter(|g: &f64| g.is_finite() && *g > 0.0).ok_or_else(|| format!("GRID={v}: needs a positive number"))?),
            "BOUNDARY" if v.eq_ignore_ascii_case("PICK") => pick = true,
            "BOUNDARY" => boundary = Some(v.trim_start_matches('#').to_owned()),
            "CUT" => cut_f = factor(k, v)?,
            "FILL" => fill_f = factor(k, v)?,
            _ => return Err(format!("Unknown option '{k}' (GRID, BOUNDARY, CUT, FILL)")),
        }
    }
    Ok(VolumeArgs { base: base.clone(), comp: comp.clone(), grid, boundary, pick, cut: cut_f, fill: fill_f, opts })
}

/// `RD_SURFVOLUME <base> <comparison> [GRID=<m>] [BOUNDARY=#<h>|PICK]
/// [CUT=<factor>] [FILL=<factor>]`: cut and fill between two surfaces (Civil
/// 3D's TIN volume, or grid volume with GRID=). BOUNDARY limits it to a
/// closed polyline (Civil 3D's bounded volume): the TIN method cuts the
/// base exactly along it, the grid method keeps the cells whose centre is
/// inside. CUT and FILL are Civil 3D's cut and fill factors (default 1).
/// Bare, with two surfaces, [`SurfVolumeDialog`] picks them; with fewer it
/// says so.
pub fn surf_volume(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfVolumeDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' needs two surfaces for a volume. Make them with RD_SURFCREATE.", p.name)),
            };
        }
        let a = volume_args(args)?;
        let p = project::current(host)?;
        let (b, c) = (p.surface(&a.base)?, p.surface(&a.comp)?);
        if a.pick && a.boundary.is_none() {
            let others: Vec<(String, String)> = a.opts.iter().filter(|(k, _)| k != "BOUNDARY").cloned().collect();
            let args = format!("{} {} {}", a.base.replace(' ', "_"), a.comp.replace(' ', "_"), opts_text(&others)).trim().to_owned();
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_SURFVOLUME", args, prompt: "Select the closed polyline that bounds the volume:" })));
            return Ok(());
        }
        let poly = match &a.boundary {
            Some(h) => {
                let handle = Handle::from(u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
                let e = host.entities_batch(&[handle])?.into_iter().next().flatten();
                let segs = match e.as_ref() {
                    Some(e @ (EntityType::LwPolyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline(_) | EntityType::Polyline3D(_))) => draw::entity_segments(e).unwrap_or_default(),
                    _ => return Err(format!("Object {h} is not a polyline. Pick a closed polyline.")),
                };
                Some(draw::closed_outline(&segs, 0.1).ok_or_else(|| format!("Polyline {h} is not closed (its ends are more than 1 mm apart)."))?)
            }
            None => None,
        };
        let (cut, fill, area) = match (a.grid, &poly) {
            (Some(g), _) => civil_engine::surface::grid_volume_within(&b.tin, &c.tin, g, poly.as_deref()).map_err(|e| e.to_string())?,
            (None, Some(pl)) => civil_engine::surface::tin_volume(&civil_engine::surface::bounded(&b.tin, pl), &c.tin),
            (None, None) => civil_engine::surface::tin_volume(&b.tin, &c.tin),
        };
        let method = a.grid.map_or("exactly (TIN volume)".to_owned(), |g| format!("on a {g} m grid"));
        let within = if poly.is_some() { " inside the boundary" } else { "" };
        if area == 0.0 {
            return Err(format!("'{}' and '{}' don't overlap{within}", b.name, c.name));
        }
        if a.cut != 1.0 || a.fill != 1.0 {
            let (ac, af) = (cut * a.cut, fill * a.fill);
            host.push_output(&format!("  Raw: cut {cut:.1} m³, fill {fill:.1} m³, net {:+.1} m³ (fill positive)", fill - cut));
            host.push_output(&format!("  Factors: cut × {}, fill × {}", a.cut, a.fill));
            host.push_info(&format!(
                "Civil-OCS: '{}' → '{}' {method}{within} over {area:.1} m²: adjusted cut {ac:.1} m³, adjusted fill {af:.1} m³, net {:+.1} m³ (fill positive).",
                b.name,
                c.name,
                af - ac
            ));
        } else {
            host.push_info(&format!(
                "Civil-OCS: '{}' → '{}' {method}{within} over {area:.1} m²: cut {cut:.1} m³, fill {fill:.1} m³, net {:+.1} m³ (fill positive).",
                b.name,
                c.name,
                fill - cut
            ));
        }
        Ok(())
    });
}

/// Where [`SurfVolumeDialog`] is: showing the dialog, picking the boundary
/// polyline after an OK that asked for one, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VolumeStage {
    Form,
    Pick,
    Done,
}

/// What OK does with the values: dispatch the typed line now, or keep its
/// arguments (without `BOUNDARY=PICK`) for the dispatch after the pick.
enum VolumeOk {
    Dispatch(String),
    Pick(String),
}

/// The bare `RD_SURFVOLUME` dialog: the base and comparison surface, a grid
/// spacing (blank: exact) or a boundary pick, and the CUT and FILL factors
/// (1). OK checks the values as the typed form would and dispatches it, except
/// with the boundary ticked: then it keeps the line, picks the closed polyline
/// itself and dispatches once at the end (a Dispatch may not lead into
/// `start_interactive`, or the host's Enter cancels the pick). A refusal
/// reopens the dialog with the message and the values as given. Cancel changes
/// nothing.
struct SurfVolumeDialog {
    surfaces: Vec<String>,
    base: usize,
    comp: usize,
    grid: String,
    boundary: bool,
    cut: String,
    fill: String,
    error: Option<String>,
    /// Where the dialog is: form, pick after an OK with a boundary, or dispatched.
    stage: VolumeStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
}

impl SurfVolumeDialog {
    fn new(surfaces: Vec<String>) -> Self {
        let comp = usize::from(surfaces.len() > 1);
        Self { surfaces, base: 0, comp, grid: String::new(), boundary: false, cut: "1".into(), fill: "1".into(), error: None, stage: VolumeStage::Form, rest: String::new() }
    }

    /// `None` with fewer than two surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (surfaces.len() >= 2).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Surface to Surface Volume").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not computed: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Cut and fill between two surfaces: exact, or sampled on a grid when a spacing is given. The factors multiply the cut and the fill (shrink or swell).".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "base".into(), label: "Base surface:".into(), options: self.surfaces.clone(), default_index: self.base })
        .with_control(DialogControl::Choice { id: "comp".into(), label: "Comparison surface:".into(), options: self.surfaces.clone(), default_index: self.comp })
        .with_control(DialogControl::Text { id: "grid".into(), label: "Grid spacing (m; blank: exact):".into(), default: self.grid.clone() })
        .with_control(DialogControl::Checkbox { id: "boundary".into(), label: "Pick a boundary polyline".into(), default: self.boundary })
        .with_control(DialogControl::Text { id: "cut".into(), label: "Cut factor (1: as measured):".into(), default: self.cut.clone() })
        .with_control(DialogControl::Text { id: "fill".into(), label: "Fill factor (1: as measured):".into(), default: self.fill.clone() })
        .submit_label("Compute")
    }

    /// Keep the submitted values, then what OK does with them, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<VolumeOk, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GRID", "Grid spacing"), ("CUT", "Cut factor"), ("FILL", "Fill factor")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<VolumeOk, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.base = choice("base", self.surfaces.len(), self.base);
        self.comp = choice("comp", self.surfaces.len(), self.comp);
        if let Some(DialogValue::Text(t)) = values.get("grid") {
            self.grid = t.trim().to_owned();
        }
        if let Some(DialogValue::Bool(b)) = values.get("boundary") {
            self.boundary = *b;
        }
        if let Some(DialogValue::Text(t)) = values.get("cut") {
            self.cut = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("fill") {
            self.fill = t.trim().to_owned();
        }
        let (base, comp) = (&self.surfaces[self.base], &self.surfaces[self.comp]);
        if base.eq_ignore_ascii_case(comp) {
            return Err(format!("'{base}' and '{comp}' are the same surface; choose two different ones"));
        }
        // The typed line carries each name as one word with _ for its
        // spaces: that is how the two names split on it. Anything else
        // could not be read back as the surfaces chosen.
        let token = |name: &str| {
            if name.split_whitespace().collect::<Vec<_>>().join(" ") != name || name.contains(['_', '=', '#']) {
                return Err(format!("'{name}': the typed line can't carry this surface's name (single spaces between words; no _, = or #)"));
            }
            Ok(name.replace(' ', "_"))
        };
        let (base_token, comp_token) = (token(base)?, token(comp)?);
        // The typed form's own checks, on the same values.
        let mut opts = Vec::new();
        if !self.grid.is_empty() {
            self.grid.parse::<f64>().ok().filter(|g| *g > 0.0).ok_or_else(|| format!("GRID='{}': needs a positive number", self.grid))?;
            opts.push(("GRID".to_string(), self.grid.clone()));
        }
        if self.boundary {
            opts.push(("BOUNDARY".to_string(), "PICK".to_string()));
        }
        let factor = |k: &str, v: &str| v.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0).ok_or_else(|| format!("{k}='{v}': needs a factor of 0 or more"));
        factor("CUT", &self.cut)?;
        factor("FILL", &self.fill)?;
        opts.push(("CUT".to_string(), self.cut.clone()));
        opts.push(("FILL".to_string(), self.fill.clone()));
        let args = format!("{base_token} {comp_token} {}", opts_text(&opts));
        // The line must read back as the surfaces chosen, not others: each
        // typed name is resolved as the command's find_named resolves it.
        let parsed = volume_args(&args)?;
        let names: Vec<&str> = self.surfaces.iter().map(String::as_str).collect();
        let read = |t: &str| find_named(&names, t).map(|i| self.surfaces[i].as_str());
        if read(&parsed.base) != Some(base.as_str()) || read(&parsed.comp) != Some(comp.as_str()) {
            return Err(format!("the typed line would read the names as '{}' and '{}'", parsed.base, parsed.comp));
        }
        Ok(if self.boundary {
            // The typed pick re-runs the command with a bare #<handle>: a
            // BOUNDARY=PICK left in would ask for the pick all over again.
            let kept: Vec<(String, String)> = opts.iter().filter(|(k, _)| k != "BOUNDARY").cloned().collect();
            VolumeOk::Pick(format!("{base_token} {comp_token} {}", opts_text(&kept)))
        } else {
            VolumeOk::Dispatch(format!("RD_SURFVOLUME {args}"))
        })
    }
}

impl InteractiveCommand for SurfVolumeDialog {
    fn prompt(&self) -> String {
        match self.stage {
            VolumeStage::Form => match &self.error {
                Some(e) => format!("RD_SURFVOLUME  {e}. Fix the values:"),
                None => "RD_SURFVOLUME  Surface to surface volume:".into(),
            },
            VolumeStage::Pick => "RD_SURFVOLUME  Select the closed polyline that bounds the volume:".into(),
            VolumeStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open. After an OK that asks for a
    /// boundary, it cancels the pick unless a polyline was picked, as the
    /// typed form's PickObject does; it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            VolumeStage::Form => CommandStep::NeedPoint,
            VolumeStage::Done => CommandStep::Done,
            VolumeStage::Pick => CommandStep::Cancel,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == VolumeStage::Form).then(|| self.dialog())
    }
    /// After an OK that asks for a boundary, the next click picks the closed
    /// polyline, as the typed form's PickObject does.
    fn needs_object_pick(&self) -> bool {
        self.stage == VolumeStage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != VolumeStage::Pick {
            return CommandStep::Cancel;
        }
        self.stage = VolumeStage::Done;
        CommandStep::Dispatch(format!("RD_SURFVOLUME {} #{:X}", self.rest, u64::from(handle)))
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = VolumeStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(VolumeOk::Pick(rest)) => {
                // Keep the line and pick the polyline here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.rest = rest;
                self.error = None;
                self.stage = VolumeStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(VolumeOk::Dispatch(line)) => {
                self.stage = VolumeStage::Done;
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

/// `RD_VOLUMES [alignment] [GROUP=] [CORRIDOR=] [SURF=]`: cut and fill
/// between a surface and a corridor's top at each sample line, and volumes
/// by average end area (Civil 3D's Compute Materials and Volume Report).
/// Writes `<project>/reports/<corridor>_<group>_Volumes.csv`.
pub(super) struct VolumeRun {
    /// The group's alignment (its label set sizes the table text).
    pub(super) alignment: String,
    pub(super) corridor: String,
    pub(super) group: String,
    pub(super) surface: String,
    pub(super) rows: Vec<civil_engine::section::VolumeRow>,
    /// The rows' internal stations (distance along the alignment), for the
    /// mass haul: `rows` show displayed stations.
    pub(super) internal: Vec<f64>,
    /// What the message adds: sample lines the corridor has no section at
    /// (outside it or between its regions), and lines that cross no ground
    /// at all (both empty when coverage is full). The rows and the CSV are
    /// the same either way.
    pub(super) warnings: Vec<String>,
    at: Option<String>,
    dir: std::path::PathBuf,
}

/// The options of RD_VOLUMES and RD_VOLUMETABLE as the typed form reads
/// them (names as given; the lookups read `_` as a space).
#[derive(Debug, Default, PartialEq)]
struct VolArgs {
    /// The words that name the alignment (empty: none).
    alignment: String,
    hex: Option<String>,
    group: Option<String>,
    corridor: Option<String>,
    surf: Option<String>,
    at: Option<String>,
}

fn earthwork_args(args: &str) -> Result<VolArgs, String> {
    let (opts, hex, alignment) = split_args(args);
    let mut v = VolArgs { alignment, hex, ..Default::default() };
    for (k, val) in opts {
        let slot = match k.as_str() {
            "GROUP" => &mut v.group,
            "CORRIDOR" => &mut v.corridor,
            "SURF" => &mut v.surf,
            "AT" => &mut v.at,
            _ => return Err(format!("Unknown option '{k}' (GROUP, CORRIDOR, SURF)")),
        };
        *slot = Some(val);
    }
    Ok(v)
}

/// The earthwork rows shared by RD_VOLUMES and RD_VOLUMETABLE; `None` after
/// starting an alignment pick.
pub(super) fn volume_run(host: &mut dyn HostApi, command: &'static str, args: &str) -> Result<Option<VolumeRun>, String> {
    // Unknown options are refused before any pick.
    earthwork_args(args)?;
    let (mut opts, hex, rest) = split_args(args);
    let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
    // AT= places the table's corner; the report writes no drawing.
    if at.is_some() && command == "RD_VOLUMES" {
        return Err("Unknown option 'AT' (GROUP, CORRIDOR, SURF); the corner is for RD_VOLUMETABLE".into());
    }
    let Some(alignment) = alignment_or_pick(host, command, &opts, hex, rest)? else { return Ok(None) };
    let p = project::current(host)?;
    let a = load(host, &alignment)?;
    volume_calc(&p, &a, alignment, opts, at).map(Some)
}

/// The corridor named by `CORRIDOR=`, or the alignment's only one.
/// Looked up with find_named: a listed `Main_Road` is not `Main Road`.
fn pick_corridor(p: &Project, alignment: &str, corridor: Option<String>) -> Result<civil_engine::corridor::CorridorData, String> {
    let mut corridors: Vec<_> = p.corridors().into_iter().filter(|c| c.alignment.eq_ignore_ascii_case(alignment)).collect();
    let damaged = || civil_engine::project::unreadable_note("corridor", &p.damaged_corridor_files());
    match corridor {
        Some(n) => {
            let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
            let i = find_named(&names, &n).ok_or_else(|| format!("'{alignment}' has no corridor '{}'{}", n.replace('_', " "), damaged()))?;
            Ok(corridors.swap_remove(i))
        }
        None if corridors.len() == 1 => Ok(corridors.into_iter().next().unwrap()),
        None if corridors.is_empty() => Err(format!("{}{}", corridor_first(alignment), damaged())),
        None => Err("Several corridors on this alignment; name one with CORRIDOR=".into()),
    }
}

/// The earthwork of alignment `a` (named `alignment` if it has no name)
/// with the options GROUP, CORRIDOR and SURF, or why the command refuses.
pub(super) fn volume_calc(p: &Project, a: &Alignment, alignment: String, mut opts: Vec<(String, String)>, at: Option<String>) -> Result<VolumeRun, String> {
    use civil_engine::section::{area_between, average_end_area};
    let alignment = a.name.clone().unwrap_or(alignment);
    let g = sample_group(p, &alignment, &mut opts)?;
    // Looked up with find_named: a listed `old_ground` is not `old ground`.
    let take = |opts: &mut Vec<(String, String)>, k: &str| opts.iter().position(|(o, _)| o == k).map(|i| opts.remove(i).1);
    let corridor = take(&mut opts, "CORRIDOR");
    let surf = take(&mut opts, "SURF");
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (GROUP, CORRIDOR, SURF)"));
    }
    let c = pick_corridor(p, &alignment, corridor)?;
    let surfaces = p.surfaces();
    let snames: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
    // The corridor's target surface by default (Civil 3D: existing ground).
    let eg = match surf {
        Some(n) => find_named(&snames, &n).ok_or_else(|| format!("No surface '{}'", n.replace('_', " ")))?,
        None => {
            let t = c.surface.as_deref().ok_or("Name the existing ground surface with SURF=")?;
            snames.iter().position(|s| s.eq_ignore_ascii_case(t)).ok_or_else(|| format!("No surface '{t}'"))?
        }
    };
    let eg = &surfaces[eg];
    let inp = corridor_inputs(p, &c, &surfaces)?;
    let ground = inp.surface.as_ref().map(ground_of);
    let idx = civil_engine::surface::TinIndex::new(&eg.tin);
    let mut areas = Vec::new();
    // Displayed stations the table cannot show honestly: no corridor
    // section there (outside it or between its regions), or no ground
    // under the line (a zero then is not a measured zero). Shown in the
    // message only, never in the rows; the index keeps their place in the
    // group so a run of consecutive lines is reported as one span.
    let mut outside: Vec<(usize, f64)> = Vec::new();
    let mut no_ground: Vec<(usize, f64)> = Vec::new();
    let tg = inp.targets();
    let glines = g.lines(a).map_err(|e| e.to_string())?;
    inp.with_slots(|slotted, slines| -> Result<(), String> {
        for (i, l) in glines.iter().enumerate() {
            let gfn = ground.as_ref().map(|f| f as civil_engine::corridor::GroundAt);
            let Some(sec) = civil_engine::corridor::section_slotted(a, &inp.profile, slotted, &c, l.station, gfn, &tg, slines).map_err(|e| e.to_string())? else {
                outside.push((i, l.station));
                continue;
            };
            // Earthwork is to the subgrade (Civil 3D's datum), not the top.
            let design = vec![civil_engine::corridor::datum_line(&sec)];
            let eg_runs = l.section(&idx);
            if eg_runs.is_empty() {
                no_ground.push((i, l.station));
            }
            // Lengths are along the alignment, so the rows are built on
            // internal stations: a station equation's displayed jump must
            // not be counted as distance.
            areas.push((a.station_to_internal(l.station), area_between(&eg_runs, &design), area_between(&design, &eg_runs)));
        }
        Ok(())
    })?;
    if areas.len() < 2 {
        return Err("Fewer than two sample lines lie on the corridor's profile.".into());
    }
    let mut warnings = Vec::new();
    if !outside.is_empty() {
        warnings.push(format!(
            "{} ({}) {} no section on corridor '{}' and {} left out.",
            plural(outside.len(), "sample line"),
            station_runs(&outside),
            one_or(outside.len(), "has", "have"),
            c.name,
            one_or(outside.len(), "is", "are")
        ));
    }
    if !no_ground.is_empty() {
        warnings.push(format!(
            "{} ({}) {} not cross surface '{}'; {} as zero.",
            plural(no_ground.len(), "sample line"),
            station_runs(&no_ground),
            one_or(no_ground.len(), "does", "do"),
            eg.name,
            one_or(no_ground.len(), "its area counts", "their areas count")
        ));
    }
    let mut rows = average_end_area(&areas);
    let internal = rows.iter().map(|r| r.station).collect();
    // Show displayed stations (a gap's multiples all read as the equation
    // point's ahead value).
    for r in &mut rows {
        r.station = a.internal_to_station(r.station);
    }
    Ok(VolumeRun { alignment: alignment.clone(), corridor: c.name, group: g.name, surface: eg.name.clone(), rows, internal, warnings, at, dir: p.dir.clone() })
}

/// The displayed stations of a warning as one span per run of consecutive
/// sample lines, in group order: "0+000.00 to 0+020.00, 0+180.00 to
/// 0+200.00". A one-line run is the station alone. `lines` holds
/// `(glines index, station)` pairs.
pub(super) fn station_runs(lines: &[(usize, f64)]) -> String {
    let at = |s: f64| draw::format_station(s, 2);
    let mut runs: Vec<(f64, f64)> = Vec::new();
    let mut prev: Option<usize> = None;
    for &(i, s) in lines {
        let join = prev.is_some_and(|p| p + 1 == i);
        match runs.last_mut() {
            Some((_, end)) if join => *end = s,
            _ => runs.push((s, s)),
        }
        prev = Some(i);
    }
    runs.iter().map(|&(f, l)| if f != l { format!("{} to {}", at(f), at(l)) } else { at(f) }).collect::<Vec<_>>().join(", ")
}

/// `args` as `RD_QUANTITIES` reads them: the alignment (its name, or
/// `#<handle>` for a picked one), GROUP and CORRIDOR. Shared with
/// [`QuantitiesDialog`], so its line reads back as the typed form does.
#[derive(Debug, PartialEq)]
struct QuantitiesArgs {
    /// The words naming the alignment (empty when none was given).
    alignment: String,
    hex: Option<String>,
    group: Option<String>,
    corridor: Option<String>,
}

fn quantities_args(args: &str) -> Result<QuantitiesArgs, String> {
    let (mut opts, hex, alignment) = split_args(args);
    // The first GROUP= and CORRIDOR= win, as sample_group and pick_corridor
    // read them; any other option is unknown.
    let take = |opts: &mut Vec<(String, String)>, k: &str| opts.iter().position(|(o, _)| o == k).map(|i| opts.remove(i).1);
    let group = take(&mut opts, "GROUP");
    let corridor = take(&mut opts, "CORRIDOR");
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (GROUP, CORRIDOR)"));
    }
    Ok(QuantitiesArgs { alignment, hex, group, corridor })
}

/// `RD_QUANTITIES [alignment] [GROUP=] [CORRIDOR=]`: Civil 3D's material
/// volumes. At each sample line, the area of the corridor's shapes per
/// material; volumes by average end area. Writes
/// `<project>/reports/<corridor>_<group>_Quantities.csv`. Bare, with a
/// project open, [`QuantitiesDialog`] asks for the alignment, group and
/// corridor; with no alignments it says so.
pub fn quantities(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match QuantitiesDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(Need::Alignment.line()),
            };
        }
        // Unknown options are refused before any pick.
        let parsed = quantities_args(args)?;
        let mut opts = Vec::new();
        if let Some(g) = parsed.group {
            opts.push(("GROUP".to_string(), g));
        }
        if let Some(c) = parsed.corridor {
            opts.push(("CORRIDOR".to_string(), c));
        }
        let Some(alignment) = alignment_or_pick(host, "RD_QUANTITIES", &opts, parsed.hex, parsed.alignment)? else { return Ok(()) };
        let p = project::current(host)?;
        let a = load(host, &alignment)?;
        let (q, c, g, warnings) = quantities_calc(&p, &a, alignment, opts)?;
        let mut csv = String::from("Station");
        for m in &q.materials {
            for what in ["Area", "Volume", "Cumulative"] {
                csv.push(',');
                csv.push_str(&crate::sview::csv_field(&format!("{m} {what}")));
            }
        }
        csv.push('\n');
        for r in &q.rows {
            csv.push_str(&draw::format_station(r.station, 2));
            for k in 0..q.materials.len() {
                csv.push_str(&format!(",{:.3},{:.3},{:.3}", r.area[k], r.volume[k], r.cumulative[k]));
            }
            csv.push('\n');
        }
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}_{}_Quantities.csv", project::file_stem(&c.name), project::file_stem(&g.name)));
        civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let html = crate::rptout::html_beside(&path, &csv, &format!("Material Quantities — {} / {}", c.name, g.name), &p.name)?;
        host.push_output(&format!("  HTML: {}", html.display()));
        let last = q.rows.last().unwrap();
        let totals: Vec<String> = q.materials.iter().zip(&last.cumulative).map(|(m, v)| format!("{m} {v:.1} m³")).collect();
        let mut msg = format!("Civil-OCS: '{}' over {} sections: {}. Table in {}.", c.name, q.rows.len(), totals.join(", "), path.display());
        for w in &warnings {
            msg.push(' ');
            msg.push_str(w);
        }
        host.push_info(&msg);
        next_in_job(host, "RD_QUANTITIES");
        Ok(())
    });
}

/// The material quantities of alignment `a` (named `alignment` if it has no
/// name) with the options GROUP and CORRIDOR, or why the command refuses.
/// The last element is what the message adds: sample lines the corridor has
/// no section at (outside it or between its regions), as RD_VOLUMES says.
fn quantities_calc(
    p: &Project,
    a: &Alignment,
    alignment: String,
    mut opts: Vec<(String, String)>,
) -> Result<(civil_engine::corridor::Quantities, civil_engine::corridor::CorridorData, civil_engine::section::SampleLines, Vec<String>), String> {
    let alignment = a.name.clone().unwrap_or(alignment);
    let g = sample_group(p, &alignment, &mut opts)?;
    let corridor = opts.iter().position(|(o, _)| o == "CORRIDOR").map(|i| opts.remove(i).1);
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (GROUP, CORRIDOR)"));
    }
    let c = pick_corridor(p, &alignment, corridor)?;
    let surfaces = p.surfaces();
    let inp = corridor_inputs(p, &c, &surfaces)?;
    let ground = inp.surface.as_ref().map(ground_of);
    let mut sections = Vec::new();
    // Displayed stations the table leaves out: no corridor section there.
    // Shown in the message only, never in the rows; the index keeps their
    // place in the group so a run of consecutive lines is one span.
    let mut outside: Vec<(usize, f64)> = Vec::new();
    let tg = inp.targets();
    let glines = g.lines(a).map_err(|e| e.to_string())?;
    inp.with_slots(|slotted, slines| -> Result<(), String> {
        for (i, l) in glines.iter().enumerate() {
            let gfn = ground.as_ref().map(|f| f as civil_engine::corridor::GroundAt);
            let Some(sec) = civil_engine::corridor::section_slotted(a, &inp.profile, slotted, &c, l.station, gfn, &tg, slines).map_err(|e| e.to_string())? else {
                outside.push((i, l.station));
                continue;
            };
            // Volumes are spaced along the alignment: a station equation's
            // displayed jump is not distance (the same fix RD_VOLUMES has).
            sections.push((a.station_to_internal(l.station), sec.placed.material_areas()));
        }
        Ok(())
    })?;
    if sections.len() < 2 {
        return Err("Fewer than two sample lines lie on the corridor's profile.".into());
    }
    let mut q = civil_engine::corridor::quantities(&sections);
    if q.materials.is_empty() {
        return Err(format!("The assemblies of '{}' have no shapes (save a composer copy with shapes from RD_COMPOSER)", c.name));
    }
    // Show displayed stations, as the volumes report does.
    for r in &mut q.rows {
        r.station = a.internal_to_station(r.station);
    }
    let mut warnings = Vec::new();
    if !outside.is_empty() {
        warnings.push(format!(
            "{} ({}) {} no section on corridor '{}' and {} left out.",
            plural(outside.len(), "sample line"),
            station_runs(&outside),
            one_or(outside.len(), "has", "have"),
            c.name,
            one_or(outside.len(), "is", "are")
        ));
    }
    Ok((q, c, g, warnings))
}

/// A sample line group or corridor as [`QuantitiesDialog`] lists it.
#[derive(Debug, Clone, PartialEq)]
struct ListedOn {
    alignment: String,
    name: String,
}

impl ListedOn {
    fn label(&self) -> String {
        format!("{} (on {})", self.name, self.alignment)
    }
}

/// The bare `RD_QUANTITIES` dialog: the alignment, its sample line group and
/// its corridor, with every alignment's groups and corridors listed (each
/// labelled with its alignment), and the report file the chosen pair writes.
/// OK reads its line back through [`quantities_args`] and the command's own
/// refusals, calculation included, then dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes nothing.
struct QuantitiesDialog {
    /// The project's named alignments.
    aligns: Vec<String>,
    /// Every alignment's sample line groups.
    groups: Vec<ListedOn>,
    /// Every alignment's corridors.
    corridors: Vec<ListedOn>,
    /// For the full check on OK (`None` in tests: names only).
    project: Option<Project>,
    /// `aligns[alignment]`.
    alignment: usize,
    /// `groups[group]`.
    group: usize,
    /// `corridors[corridor]`.
    corridor: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl QuantitiesDialog {
    /// Opens on the first alignment with both a sample line group and a
    /// corridor (the first of each), so the values shown are the ones the
    /// command can report on.
    fn new(aligns: Vec<String>, groups: Vec<ListedOn>, corridors: Vec<ListedOn>) -> Self {
        let has = |a: &String| groups.iter().any(|g| g.alignment == *a) && corridors.iter().any(|c| c.alignment == *a);
        let alignment = aligns.iter().position(has).unwrap_or(0);
        let first = |a: &String, list: &[ListedOn]| list.iter().position(|x| x.alignment == *a).unwrap_or(0);
        let (group, corridor) = match aligns.get(alignment) {
            Some(a) => (first(a, &groups), first(a, &corridors)),
            None => (0, 0),
        };
        Self { aligns, groups, corridors, project: None, alignment, group, corridor, error: None, closed: false }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        if aligns.is_empty() {
            return None;
        }
        let groups: Vec<ListedOn> = aligns
            .iter()
            .flat_map(|a| p.sample_groups(a).into_iter().map(move |g| ListedOn { alignment: a.clone(), name: g.name }))
            .collect();
        let all = p.corridors();
        let corridors: Vec<ListedOn> = aligns
            .iter()
            .flat_map(|a| all.iter().filter(|c| c.alignment.eq_ignore_ascii_case(a)).map(move |c| ListedOn { alignment: a.clone(), name: c.name.clone() }))
            .collect();
        let mut d = Self::new(aligns, groups, corridors);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    /// The group dropdown's labels. With no groups at all it says so;
    /// choosing that is refused on OK.
    fn group_options(&self) -> Vec<String> {
        if self.groups.is_empty() {
            return vec!["(no sample line groups)".into()];
        }
        self.groups.iter().map(ListedOn::label).collect()
    }

    /// The corridor dropdown's labels. With no corridors at all it says so;
    /// choosing that is refused on OK.
    fn corridor_options(&self) -> Vec<String> {
        if self.corridors.is_empty() {
            return vec!["(no corridors)".into()];
        }
        self.corridors.iter().map(ListedOn::label).collect()
    }

    /// The report file for the values shown, or why there isn't one yet.
    fn report_file(&self) -> String {
        let Some(a) = self.aligns.get(self.alignment) else { return "No alignment to report.".into() };
        let Some(g) = self.groups.get(self.group) else { return Need::SampleLines.line() };
        let Some(c) = self.corridors.get(self.corridor) else { return Need::Corridor.line() };
        if g.alignment != *a || c.alignment != *a {
            return format!("The chosen group or corridor is on another alignment, so there is no report for '{a}' yet.");
        }
        format!("Report file: reports/{}_{}_Quantities.csv", project::file_stem(&c.name), project::file_stem(&g.name))
    }

    fn dialog(&self) -> DialogDef {
        let groups = self.group_options();
        let group = self.group.min(groups.len().saturating_sub(1));
        let corridors = self.corridor_options();
        let corridor = self.corridor.min(corridors.len().saturating_sub(1));
        let mut d = DialogDef::new("Material Quantities").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "A CSV of each corridor shape's area per material at each sample line, with volumes by average end area, written to the project's reports/ (a file of the same name is replaced).".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.aligns.clone(), default_index: self.alignment })
        .with_control(DialogControl::Choice { id: "group".into(), label: "Sample line group".into(), options: groups, default_index: group })
        .with_control(DialogControl::Choice { id: "corridor".into(), label: "Corridor".into(), options: corridors, default_index: corridor })
        .with_control(DialogControl::InfoText { text: self.report_file(), align_h: None })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.alignment = choice("alignment", self.aligns.len(), self.alignment);
        self.group = choice("group", self.groups.len(), self.group.min(self.groups.len().saturating_sub(1)));
        self.corridor = choice("corridor", self.corridors.len(), self.corridor.min(self.corridors.len().saturating_sub(1)));
        let alignment = self.aligns[self.alignment].clone();
        // The typed line carries the alignment as words.
        let words = alignment.split_whitespace().collect::<Vec<_>>().join(" ");
        if alignment.is_empty() || words != alignment || alignment.contains(['=', '#']) {
            return Err(format!("'{alignment}': the typed line can't carry this alignment's name (single spaces, no = or #)"));
        }
        // The alignment's own groups, as sample_group reads them.
        let names: Vec<&str> = self.groups.iter().filter(|g| g.alignment == alignment).map(|g| g.name.as_str()).collect();
        if names.is_empty() {
            return Err(sample_lines_first(&alignment));
        }
        let Some(g) = self.groups.get(self.group) else { return Err("there is no sample line group to report".into()) };
        if g.alignment != alignment {
            return Err(format!("'{alignment}' has no sample line group '{}'", g.name.replace('_', " ")));
        }
        let group = carried_token(&g.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this group's name (single spaces, no = or #)", g.name)
        })?;
        // The typed form reads GROUP= with `_` for spaces, so the token must
        // find this group and not another on the alignment.
        match find_named(&names, &group) {
            Some(i) if names[i] == g.name.as_str() => {}
            Some(_) => return Err(format!("'{}': the typed line reads it as another sample line group", g.name)),
            None => return Err(format!("'{alignment}' has no sample line group '{}'", g.name)),
        }
        // The alignment's own corridors, as pick_corridor reads them.
        let names: Vec<&str> = self.corridors.iter().filter(|c| c.alignment == alignment).map(|c| c.name.as_str()).collect();
        if names.is_empty() {
            return Err(corridor_first(&alignment));
        }
        let Some(c) = self.corridors.get(self.corridor) else { return Err("there is no corridor to report".into()) };
        if c.alignment != alignment {
            return Err(format!("'{alignment}' has no corridor '{}'", c.name.replace('_', " ")));
        }
        let corridor = carried_token(&c.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this corridor's name (single spaces, no = or #)", c.name)
        })?;
        match find_named(&names, &corridor) {
            Some(i) if names[i] == c.name.as_str() => {}
            Some(_) => return Err(format!("'{}': the typed line reads it as another corridor", c.name)),
            None => return Err(format!("'{alignment}' has no corridor '{}'", c.name)),
        }
        let line = format!("RD_QUANTITIES {alignment} GROUP={group} CORRIDOR={corridor}");
        // The typed parser must read back the alignment, group and corridor
        // the dialog showed, not just any line.
        let read = quantities_args(line.strip_prefix("RD_QUANTITIES ").unwrap())?;
        if read.hex.is_some() || read.alignment != alignment || read.group.as_deref() != Some(group.as_str()) || read.corridor.as_deref() != Some(corridor.as_str()) {
            return Err(format!("'{alignment}': the typed line would read the alignment, group or corridor differently"));
        }
        if let Some(p) = &self.project {
            let data = p.alignment_stored(&alignment)?;
            let a = Alignment::new(&data).map_err(|e| e.to_string())?;
            quantities_calc(p, &a, alignment, vec![("GROUP".to_string(), group), ("CORRIDOR".to_string(), corridor)])?;
        }
        Ok(line)
    }
}

impl InteractiveCommand for QuantitiesDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_QUANTITIES  {e}. Fix the values:"),
            None => "RD_QUANTITIES  Material quantities:".into(),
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

/// Bare, `RD_VOLUMES` opens [`VolumesDialog`] (with no alignments, pick one).
pub fn volumes(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            if let Some(d) = VolumesDialog::from_project(&project::current(host)?, "RD_VOLUMES") {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let Some(VolumeRun { corridor, group, surface, rows, warnings, dir, .. }) = volume_run(host, "RD_VOLUMES", args)? else { return Ok(()) };
        // Net is fill − cut, fill positive, as every net volume reads
        // (user, 2026-12-02; before, this table and its line were cut
        // positive and said nothing).
        let mut csv = String::from("Station,CutArea,FillArea,CutVolume,FillVolume,CumCut,CumFill,CumNet (fill positive)\n");
        for r in &rows {
            csv.push_str(&format!(
                "{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}\n",
                draw::format_station(r.station, 2),
                r.cut_area,
                r.fill_area,
                r.cut,
                r.fill,
                r.cum_cut,
                r.cum_fill,
                civil_engine::section::net(r.cum_cut, r.cum_fill)
            ));
        }
        let dir = dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}_{}_Volumes.csv", project::file_stem(&corridor), project::file_stem(&group)));
        civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let project_name = dir.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let html = crate::rptout::html_beside(&path, &csv, &format!("Earthwork Volumes — {corridor} / {group} against {surface}"), &project_name)?;
        host.push_output(&format!("  HTML: {}", html.display()));
        let last = rows.last().unwrap();
        let mut msg = format!(
            "Civil-OCS: '{}' against '{}' over {} sections: cut {:.1} m³, fill {:.1} m³, net {:+.1} m³ (fill positive). Table in {}.",
            corridor,
            surface,
            rows.len(),
            last.cum_cut,
            last.cum_fill,
            civil_engine::section::net(last.cum_cut, last.cum_fill),
            path.display()
        );
        for w in &warnings {
            msg.push(' ');
            msg.push_str(w);
        }
        host.push_info(&msg);
        next_in_job(host, "RD_VOLUMES");
        Ok(())
    });
}

/// One alignment in [`VolumesDialog`]: its sample line groups, and its
/// corridors with their target surfaces.
struct VolAlign {
    name: String,
    groups: Vec<String>,
    corridors: Vec<(String, Option<String>)>,
}

/// The bare `RD_MASSHAUL` dialog, or `None` with nothing to analyse.
/// Why the volume table and the mass haul have nothing to work on: what
/// the project lacks, in the one wording ([`Need::line`]); or, with all
/// three kinds there, that no alignment has both of its own.
pub(super) fn no_volumes_yet(p: &Project) -> String {
    match [Need::Surface, Need::Corridor, Need::SampleLines].into_iter().find(|n| n.missing(p)) {
        Some(n) => n.line(),
        None => format!("No alignment has both a corridor and a sample line group. {}", needs_line("RD_SAMPLELINES", "Create a sample line group on the corridor's alignment")),
    }
}

pub(super) fn mass_haul_dialog(p: &Project) -> Option<Box<dyn InteractiveCommand>> {
    VolumesDialog::from_project(p, "RD_MASSHAUL").filter(|d| d.can_tabulate()).map(|d| Box::new(d) as Box<dyn InteractiveCommand>)
}

/// The bare `RD_VOLUMES`, `RD_VOLUMETABLE` and `RD_MASSHAUL` dialog: the alignment, its
/// sample line group, corridor and existing ground surface, filled in as
/// the typed form resolves them (the corridor's target surface). OK reads
/// the typed line back through [`earthwork_args`] (a name it can't carry is
/// refused), checks it as the typed form does, calculation included, and
/// dispatches it; RD_VOLUMETABLE first takes the table's corner here, so
/// its one Dispatch carries `AT=` (a Dispatch into a prompt would be
/// cancelled: see `PickAlignmentThenPoint`). A refusal reopens it with the
/// error.
///
/// The host can't refresh a Choice's options while the dialog is open, so
/// an OK with another alignment reopens it with that alignment's groups
/// and corridors (same names kept); another corridor reopens it when the
/// surface left untouched becomes that corridor's target.
struct VolumesDialog {
    /// RD_VOLUMES or RD_VOLUMETABLE.
    command: &'static str,
    /// RD_VOLUMETABLE after OK: the line, waiting for the corner.
    corner: Option<String>,
    aligns: Vec<VolAlign>,
    surfaces: Vec<String>,
    /// For the full check on OK (`None` in tests: names only).
    project: Option<Project>,
    align: usize,
    group: usize,
    corridor: usize,
    surf: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `CorridorDialog`).
    closed: bool,
    /// RD_MASSHAUL's own fields as typed: NAME, SWELL, SHRINK, FREEHAUL.
    mass: [String; 4],
    /// RD_MASSHAUL: the recorded views' names. Enter at the corner keeps
    /// the place of the one named.
    mass_views: Vec<String>,
}

/// RD_MASSHAUL's own option keys, in the dialog's order.
const MASS_KEYS: [&str; 4] = ["NAME", "SWELL", "SHRINK", "FREEHAUL"];
/// The mass haul fields as the dialog opens: no name, no swell or shrink,
/// no free haul.
const MASS_DEFAULTS: [&str; 4] = ["", "1", "1", ""];

impl VolumesDialog {
    /// `None` without an alignment.
    fn from_project(p: &Project, command: &'static str) -> Option<Self> {
        let corridors = p.corridors();
        let aligns: Vec<_> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let name = Alignment::new(d).ok()?.name?;
                let groups = p.sample_groups(&name).into_iter().map(|g| g.name).collect();
                let corridors = corridors.iter().filter(|c| c.alignment.eq_ignore_ascii_case(&name)).map(|c| (c.name.clone(), c.surface.clone())).collect();
                Some(VolAlign { name, groups, corridors })
            })
            .collect();
        if aligns.is_empty() {
            return None;
        }
        let mut d = Self::new(aligns, p.surfaces().into_iter().map(|s| s.name).collect());
        d.command = command;
        if command == "RD_MASSHAUL" {
            d.mass_views = p.mass_hauls().into_iter().map(|v| v.name).collect();
        }
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    fn new(aligns: Vec<VolAlign>, surfaces: Vec<String>) -> Self {
        // Start on the first alignment with sample lines (the first one may have none).
        let align = aligns.iter().position(|a| !a.groups.is_empty()).unwrap_or(0);
        let mut d = Self { command: "RD_VOLUMES", corner: None, aligns, surfaces, project: None, align, group: 0, corridor: 0, surf: 0, error: None, closed: false, mass: MASS_DEFAULTS.map(String::from), mass_views: Vec::new() };
        d.surf = d.target(align, 0);
        d
    }

    /// A surface, and an alignment with both sample lines and a corridor.
    fn can_tabulate(&self) -> bool {
        !self.surfaces.is_empty() && self.aligns.iter().any(|a| !a.groups.is_empty() && !a.corridors.is_empty())
    }

    /// The surface the typed form takes for corridor `c` of alignment `i`:
    /// its target, else the first.
    fn target(&self, i: usize, c: usize) -> usize {
        let t = self.aligns[i].corridors.get(c).and_then(|c| c.1.as_ref());
        t.and_then(|t| self.surfaces.iter().position(|s| s.eq_ignore_ascii_case(t))).unwrap_or(0)
    }

    /// RD_VOLUMETABLE or RD_MASSHAUL: OK goes on to a corner pick.
    fn picks_corner(&self) -> bool {
        matches!(self.command, "RD_VOLUMETABLE" | "RD_MASSHAUL")
    }

    /// RD_MASSHAUL naming a recorded view: Enter at the corner keeps its place.
    fn keeps_place(&self) -> bool {
        let name = self.mass[0].split_whitespace().collect::<Vec<_>>().join(" ");
        self.command == "RD_MASSHAUL" && !name.is_empty() && self.mass_views.iter().any(|v| v.eq_ignore_ascii_case(&name))
    }

    fn dialog(&self) -> DialogDef {
        let table = self.picks_corner();
        let mass = self.command == "RD_MASSHAUL";
        let title = match self.command {
            "RD_VOLUMETABLE" => "Volume Table",
            "RD_MASSHAUL" => "Mass Haul",
            _ => "Earthwork",
        };
        let mut d = DialogDef::new(title).width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not calculated: {e}"), align_h: None });
        }
        // One line: what the lists are, and where the result goes (the one
        // help line when a pick follows, AGREED section 7 rule 3).
        let after = if mass {
            "Pick Corner places the view's lower-left corner (Enter there keeps a recorded view's place)."
        } else if table {
            "Pick Corner places the table's upper-left corner."
        } else {
            "The table goes to the project's reports folder."
        };
        let a = &self.aligns[self.align];
        let none = || vec!["(none)".to_string()];
        d = d.with_control(DialogControl::InfoText { text: format!("Groups and corridors of '{}'. {after}", a.name), align_h: None })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.aligns.iter().map(|a| a.name.clone()).collect(), default_index: self.align })
            .with_control(DialogControl::Choice {
                id: "group".into(),
                label: "Sample line group".into(),
                options: if a.groups.is_empty() { none() } else { a.groups.clone() },
                default_index: self.group,
            })
            .with_control(DialogControl::Choice {
                id: "corridor".into(),
                label: "Corridor".into(),
                options: if a.corridors.is_empty() { none() } else { a.corridors.iter().map(|c| c.0.clone()).collect() },
                default_index: self.corridor,
            })
            .with_control(DialogControl::Choice {
                id: "surf".into(),
                label: "Existing ground (default: the corridor's target)".into(),
                options: if self.surfaces.is_empty() { none() } else { self.surfaces.clone() },
                default_index: self.surf,
            });
        if mass {
            let views = if self.mass_views.is_empty() { "none yet".to_string() } else { self.mass_views.join(", ") };
            d = d.with_control(DialogControl::InfoText { text: format!("Mass haul views: {views}; a recorded name redraws that view."), align_h: None });
            d = d.with_control(DialogControl::Text { id: MASS_KEYS[0].into(), label: "Name".into(), default: self.mass[0].clone() });
            let options = ["Swell (cut factor)", "Shrink (fill factor)", "Free haul (m)"]
                .iter()
                .enumerate()
                .map(|(i, label)| DialogControl::Text { id: MASS_KEYS[i + 1].into(), label: (*label).into(), default: self.mass[i + 1].clone() })
                .chain(std::iter::once(DialogControl::InfoText { text: "Swell multiplies the cut, shrink the fill; free haul blank: none.".into(), align_h: None }))
                .collect();
            let changed = self.mass[1..].iter().zip(MASS_DEFAULTS[1..].iter()).any(|(v, d)| v != d);
            d = d.with_control(super::dialog_rules::options_group_shown(options, self.error.is_some() || changed));
        }
        d.submit_label(if table { "Pick Corner" } else { "Calculate" })
    }

    /// RD_MASSHAUL's own options from its fields, checked as the typed
    /// form checks them (blank NAME and FREEHAUL are left out).
    fn mass_opts(&self) -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        let name = self.mass[0].split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() {
            if name.contains(['=', '#', '_']) {
                return Err(format!("view name '{name}': the typed line can't carry it (no =, # or _)"));
            }
            out.push(("NAME".to_string(), name.replace(' ', "_")));
        }
        for (i, k) in [(1, "SWELL"), (2, "SHRINK")] {
            let v = self.mass[i].trim();
            v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a positive number"))?;
            out.push((k.to_string(), v.to_string()));
        }
        let f = self.mass[3].trim();
        if !f.is_empty() {
            f.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("FREEHAUL={f}: needs metres, 0 or more"))?;
            out.push(("FREEHAUL".to_string(), f.to_string()));
        }
        Ok(out)
    }

    /// Keep the submitted choices, then the typed line, or why the command
    /// would refuse it.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let pick = |id: &str, n: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => Some(*index),
            _ => None,
        };
        let was = self.align;
        // The group and corridor submitted, as indices into `was`'s lists.
        if let Some(g) = pick("group", self.aligns[was].groups.len()) {
            self.group = g;
        }
        let shown = self.corridor;
        if let Some(c) = pick("corridor", self.aligns[was].corridors.len()) {
            self.corridor = c;
        }
        if let Some(i) = pick("alignment", self.aligns.len()) {
            self.align = i;
        }
        if let Some(s) = pick("surf", self.surfaces.len()) {
            self.surf = s;
        }
        for (i, k) in MASS_KEYS.iter().enumerate() {
            if let Some(DialogValue::Text(t)) = values.get(*k) {
                self.mass[i] = t.trim().to_owned();
            }
        }
        if self.align != was {
            // The lists were the other alignment's: keep the names it has.
            let (old, new) = (&self.aligns[was], &self.aligns[self.align]);
            let g = old.groups.get(self.group).and_then(|o| new.groups.iter().position(|n| n.eq_ignore_ascii_case(o))).unwrap_or(0);
            let c = old.corridors.get(self.corridor).and_then(|o| new.corridors.iter().position(|n| n.0.eq_ignore_ascii_case(&o.0))).unwrap_or(0);
            // A surface left on the shown corridor's target follows.
            if self.surf == self.target(was, shown) {
                self.surf = self.target(self.align, c);
            }
            (self.group, self.corridor) = (g, c);
            return Err(format!("the groups and corridors now show those of '{}'; check them", self.aligns[self.align].name));
        }
        if self.corridor != shown {
            let (old, new) = (self.target(self.align, shown), self.target(self.align, self.corridor));
            if self.surf == old && old != new {
                self.surf = new;
                return Err(format!("the surface now shows '{}', the target of '{}'; check it", self.surfaces[new], self.aligns[self.align].corridors[self.corridor].0));
            }
        }
        let a = &self.aligns[self.align];
        let group = a.groups.get(self.group).ok_or_else(|| sample_lines_first(&a.name))?;
        let corridor = a.corridors.get(self.corridor).ok_or_else(|| corridor_first(&a.name))?;
        let surf = self.surfaces.get(self.surf).ok_or_else(|| Need::Surface.line())?;
        let under = |s: &str| s.replace(' ', "_");
        let opts = vec![("GROUP".to_string(), under(group)), ("CORRIDOR".to_string(), under(&corridor.0)), ("SURF".to_string(), under(surf))];
        let carry_err = || format!("'{}': the typed line can't carry this alignment's name (single spaces, no = or #)", a.name);
        if a.name.contains(['=', '#']) {
            return Err(carry_err());
        }
        let line = format!("{} {} {}", self.command, opts_text(&opts), a.name);
        // The typed form's own reading of that line: the same alignment,
        // and each name finds the one chosen (as volume_calc looks it up).
        let read = earthwork_args(line.strip_prefix(self.command).unwrap())?;
        if read.alignment != a.name || read.hex.is_some() || read.at.is_some() {
            return Err(carry_err());
        }
        let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
        let corridors: Vec<&str> = a.corridors.iter().map(|c| c.0.as_str()).collect();
        let surfaces: Vec<&str> = self.surfaces.iter().map(String::as_str).collect();
        for (what, list, given, chosen) in [("sample line group", &groups, &read.group, group.as_str()), ("corridor", &corridors, &read.corridor, corridor.0.as_str()), ("surface", &surfaces, &read.surf, surf.as_str())] {
            if given.as_deref().and_then(|g| find_named(list, g)).map(|i| list[i]) != Some(chosen) {
                return Err(format!("{what} '{chosen}': the typed line can't carry this name (it reads _ as a space, and another name matches)"));
            }
        }
        let extra = if self.command == "RD_MASSHAUL" { self.mass_opts()? } else { Vec::new() };
        if let Some(p) = &self.project {
            let data = p.alignment_stored(&a.name)?;
            let al = Alignment::new(&data).map_err(|e| e.to_string())?;
            let run = volume_calc(p, &al, a.name.clone(), opts.clone(), None)?;
            if self.command == "RD_MASSHAUL" {
                let num = |k: &str| extra.iter().find(|(o, _)| o == k).and_then(|(_, v)| v.parse::<f64>().ok());
                super::mass_haul::mass_of(&run, num("SWELL").unwrap_or(1.0), num("SHRINK").unwrap_or(1.0), num("FREEHAUL"))?;
            }
        }
        if extra.is_empty() {
            return Ok(line);
        }
        let all: Vec<(String, String)> = opts.into_iter().chain(extra).collect();
        Ok(format!("{} {} {}", self.command, opts_text(&all), a.name))
    }
}

impl InteractiveCommand for VolumesDialog {
    /// Hunt (pattern 1): the groups and corridors follow the alignment, and the surface the corridor, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment", "corridor"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match (&self.corner, &self.error) {
            (Some(_), _) if self.command == "RD_MASSHAUL" && self.keeps_place() => "RD_MASSHAUL  Pick the lower-left corner of the mass haul view, Enter to keep its place:".into(),
            (Some(_), _) if self.command == "RD_MASSHAUL" => "RD_MASSHAUL  Pick the lower-left corner of the mass haul view:".into(),
            (Some(_), _) => format!("{}  Pick the upper-left corner of the table:", self.command),
            (None, Some(e)) => format!("{}  {e}. Fix the values:", self.command),
            (None, None) if self.command == "RD_VOLUMETABLE" => "RD_VOLUMETABLE  Volume table:".into(),
            (None, None) if self.command == "RD_MASSHAUL" => "RD_MASSHAUL  Mass haul:".into(),
            (None, None) => "RD_VOLUMES  Earthwork volumes:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.corner.take() {
            Some(line) => CommandStep::Dispatch(format!("{line} {}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the corner mark follows the cursor: up from it
    /// for the mass haul view, down from it for a table.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.corner.is_none() {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, self.command != "RD_MASSHAUL")
    }
    /// An Enter at the corner prompt cancels, as at any point prompt; while
    /// the dialog is open it keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        let keeps = self.keeps_place();
        if let Some(line) = self.corner.take() {
            // A recorded mass haul view is redrawn where it is.
            if keeps {
                return CommandStep::Dispatch(line);
            }
            CommandStep::Cancel
        } else if self.closed {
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
                if self.picks_corner() {
                    self.corner = Some(line);
                    return CommandStep::NeedPoint;
                }
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_VOLUMETABLE [alignment] [GROUP=] [CORRIDOR=] [SURF=]`: the earthwork
/// table of RD_VOLUMES drawn at a picked point (Road's volume Table, Civil
/// 3D's Total Volume Table) on `C-ANNO-TABL`. No arguments opens
/// [`VolumesDialog`], or says there is nothing to tabulate.
pub fn volume_table(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            let d = VolumesDialog::from_project(&p, "RD_VOLUMETABLE").filter(|d| d.can_tabulate());
            let d = d.ok_or_else(|| no_volumes_yet(&p))?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        if hex.is_none() && rest.is_empty() {
            // Alignment and corner in one interactive (see PickAlignmentThenPoint).
            project::current(host)?;
            let at = opts.iter().any(|(k, _)| k == "AT");
            PickAlignmentThenPoint::new("RD_VOLUMETABLE", opts_text(&opts), "Pick the upper-left corner of the table:", at).start(host);
            return Ok(());
        }
        let Some(run) = volume_run(host, "RD_VOLUMETABLE", args)? else { return Ok(()) };
        let Some(at) = &run.at else {
            host.start_interactive(crate::commands::polished(Box::new(PickTableCorner { args: args.to_owned() })));
            return Ok(());
        };
        // Both spellings the other tables take: AT=x,y, and the pick's
        // AT=x:y (a point-like token would be picked again).
        let origin = at_xy(&at)?;
        let p = project::current(host)?;
        let ents = volume_table_entities(&p, &run, origin);
        host.push_undo(&undo_cmd("RD_VOLUMETABLE"));
        draw::ensure_layers(host);
        let tag = crate::draw::Tag::bare("VTABLE", &format!("{}/{}", run.corridor, run.group));
        draw::erase_tagged(host, &[crate::sview::LAYER_TABLE], &tag);
        let n = draw::add_tagged(host, ents, &tag);
        host.bump_geometry();
        host.set_dirty();
        // The inputs, so a corridor rebuild or RD_LABELSIZE redraws it (B4).
        let record = crate::sview::VolumeTable {
            alignment: run.alignment.clone(),
            group: run.group.clone(),
            corridor: run.corridor.clone(),
            surface: run.surface.clone(),
            at: origin,
        };
        let mut msg = format!("Civil-OCS: volume table with {} rows ({n_entities}).", run.rows.len(), n_entities = plural(n, "entity"));
        if let Err(e) = p.save_volume_table(&record) {
            msg.push_str(&format!(" It is not recorded, so it will not follow corridor changes: {e}."));
        }
        for w in &run.warnings {
            msg.push(' ');
            msg.push_str(w);
        }
        host.push_info(&msg);
        next_in_job(host, "RD_VOLUMETABLE");
        Ok(())
    });
}

/// The table's entities, its text sized by the run's alignment's label set.
fn volume_table_entities(p: &Project, run: &VolumeRun, origin: [f64; 2]) -> Vec<ocs_plugin_api::host::EntityType> {
    let title = format!("Volumes: {} ({} vs {})", run.corridor, run.group, run.surface);
    let set = p.label_set_for(&run.alignment);
    crate::sview::volume_table(&title, &run.rows, origin, set.text_height, set.station_format)
}

/// A recorded volume table's entities, computed afresh from the project
/// (the corridor, group and surface as they are now), or why not.
pub(crate) fn recorded_volume_table_entities(p: &Project, t: &crate::sview::VolumeTable) -> Result<Vec<ocs_plugin_api::host::EntityType>, String> {
    let data = p.alignment(&t.alignment)?;
    let a = Alignment::new(&data).map_err(|e| e.to_string())?;
    let opts = vec![("GROUP".to_string(), t.group.clone()), ("CORRIDOR".to_string(), t.corridor.clone()), ("SURF".to_string(), t.surface.clone())];
    let run = volume_calc(p, &a, t.alignment.clone(), opts, None)?;
    Ok(volume_table_entities(p, &run, t.at))
}

/// Redraw the recorded volume tables drawn here that `pick` selects, in the
/// caller's undo step. A table drawn with no record (an older drawing) is
/// left as it is; an undrawn record stays undrawn. Returns how many were
/// redrawn and a line per table that could not be (it keeps what is drawn).
pub(super) fn redraw_volume_tables(host: &mut dyn HostApi, p: &Project, pick: impl Fn(&crate::sview::VolumeTable) -> bool) -> (usize, Vec<String>) {
    let tables: Vec<_> = p.volume_tables().into_iter().filter(|t| pick(t)).collect();
    if tables.is_empty() {
        return (0, Vec::new());
    }
    let drawn = draw::drawn_names(host, &[crate::sview::LAYER_TABLE], "VTABLE");
    let (mut n, mut failed) = (0, Vec::new());
    for t in tables {
        if !drawn.iter().any(|d| d.eq_ignore_ascii_case(&t.key())) {
            continue;
        }
        match recorded_volume_table_entities(p, &t) {
            Ok(ents) => {
                let tag = crate::draw::Tag::bare("VTABLE", &t.key());
                draw::erase_tagged(host, &[crate::sview::LAYER_TABLE], &tag);
                draw::add_tagged(host, ents, &tag);
                n += 1;
            }
            Err(e) => failed.push(format!("volume table '{}' ({e})", t.key())),
        }
    }
    (n, failed)
}

pub(super) struct PickTableCorner {
    args: String,
}

impl InteractiveCommand for PickTableCorner {
    fn prompt(&self) -> String {
        "RD_VOLUMETABLE  Pick the upper-left corner of the table:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_VOLUMETABLE {} {}", at_token(pt), self.args))
    }
}

/// After an alignment changes: rebuild its corridors and redraw its sample
/// lines and section views (Civil 3D keeps them dynamic).
pub(super) fn refresh_dependents(host: &mut dyn HostApi, p: &Project, alignment: &str) {
    refresh_dependents_of(host, p, alignment, None);
}

/// After profile `profile` of `alignment` changes: the same, but only the
/// corridors that use that profile (as theirs, as an elevation target or in
/// a slot line), or a profile that follows it, are marked and rebuilt. A
/// corridor on the same alignment with another profile is left alone.
pub(super) fn refresh_profile_dependents(host: &mut dyn HostApi, p: &Project, alignment: &str, profile: &str) {
    refresh_dependents_of(host, p, alignment, Some(profile));
}

/// `profile` of `alignment` and every profile rebuilt from it by a save
/// (`civil_engine::project::Project::follow`): offset profiles on the same
/// alignment and profiles superimposed from it on others, and theirs.
fn profile_and_followers(p: &Project, alignment: &str, profile: &str) -> Vec<(String, String)> {
    let all: Vec<civil_engine::profile::ProfileData> = p.alignments().into_iter().filter_map(|a| a.name).flat_map(|n| p.profiles(&n)).collect();
    let mut seen = vec![(alignment.to_string(), profile.to_string())];
    let mut i = 0;
    while i < seen.len() {
        let (a, n) = seen[i].clone();
        for q in &all {
            let offset = q.alignment.eq_ignore_ascii_case(&a) && q.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&n));
            let carried = q.superimposed_of.as_ref().is_some_and(|l| l.alignment.eq_ignore_ascii_case(&a) && l.profile.eq_ignore_ascii_case(&n));
            if (offset || carried) && !seen.iter().any(|(sa, sn)| sa.eq_ignore_ascii_case(&q.alignment) && sn.eq_ignore_ascii_case(&q.name)) {
                seen.push((q.alignment.clone(), q.name.clone()));
            }
        }
        i += 1;
    }
    seen
}

fn refresh_dependents_of(host: &mut dyn HostApi, p: &Project, alignment: &str, profile: Option<&str>) {
    use civil_engine::update::Kind;
    let changed = profile.map(|n| profile_and_followers(p, alignment, n));
    let uses = |c: &civil_engine::corridor::CorridorData| match &changed {
        Some(list) => list.iter().any(|(a, n)| civil_engine::save_review::uses_profile(c, a, n)),
        None => civil_engine::save_review::uses_alignment(c, alignment),
    };
    let reason = match profile {
        Some(n) => format!("Profile '{n}' on '{alignment}' was changed"),
        None => format!("Alignment '{alignment}' was changed"),
    };
    let mut sum = civil_engine::update::Summary::default();
    // The one update model: every corridor that uses what changed is marked,
    // those set to rebuild after a save are rebuilt here, the rest wait.
    let using: Vec<_> = p.corridors().into_iter().filter(uses).collect();
    let names: Vec<String> = using.iter().map(|c| c.name.clone()).collect();
    let split = civil_engine::update::corridors_after(&p.dir, &names, &reason);
    for (n, why) in split.waiting {
        sum.out_of_date(Kind::Corridor, n, why);
    }
    let mut rebuilt = Vec::new();
    for c in using.iter().filter(|c| split.rebuild.iter().any(|n| n.eq_ignore_ascii_case(&c.name))) {
        match draw_corridor(host, p, c) {
            Ok((_, _, surfaces)) => sum.updated(Kind::Corridor, super::rebuild::corridor_label(&c.name, surfaces)),
            Err(e) => {
                let _ = civil_engine::corridor_state::mark_out_of_date(&p.dir, &c.name, &format!("Rebuild failed: {e}"));
                sum.failed(Kind::Corridor, &c.name, e);
            }
        }
        rebuilt.push(c.name.clone());
    }
    // Volume tables drawn here follow their corridor (B4).
    let (n, failed) = redraw_volume_tables(host, p, |t| t.alignment.eq_ignore_ascii_case(alignment) || rebuilt.iter().any(|c| c.eq_ignore_ascii_case(&t.corridor)));
    for _ in 0..n {
        sum.updated(Kind::VolumeTables, "");
    }
    for f in failed {
        sum.failed(Kind::VolumeTables, f, "not updated");
    }
    // So do the mass haul views.
    super::mass_haul::redraw_mass_hauls_into(host, p, |v| v.alignment.eq_ignore_ascii_case(alignment) || rebuilt.iter().any(|c| c.eq_ignore_ascii_case(&v.corridor)), &mut sum);
    if let Ok(a) = load(host, alignment) {
        for g in p.sample_groups(alignment) {
            match draw_group(host, p, &a, &g) {
                Ok(_) => sum.updated(Kind::SampleLines, g.name.clone()),
                Err(e) => sum.failed(Kind::SampleLines, format!("{} ({alignment})", g.name), e),
            }
        }
    }
    super::rebuild::push_summary(host, &sum);
}

/// Redraw every group with section views, after a surface or alignment
/// change, and end with the one line saying what was updated. The commands
/// record into their own line through [`refresh_sections_into`]; the
/// section hunt tests call this form.
#[cfg(test)]
pub(super) fn refresh_sections(host: &mut dyn HostApi, p: &Project, alignment: Option<&str>) {
    let mut sum = civil_engine::update::Summary::default();
    refresh_sections_into(host, p, alignment, &mut sum);
    super::rebuild::push_summary(host, &sum);
}

/// [`refresh_sections`], recording what it did in `sum` for the caller's
/// own line: one section-view record per view redrawn (its sample lines go
/// with it), one volume-table record per table redrawn.
pub(super) fn refresh_sections_into(host: &mut dyn HostApi, p: &Project, alignment: Option<&str>, sum: &mut civil_engine::update::Summary) {
    use civil_engine::update::Kind;
    for v in p.section_views() {
        if alignment.is_some_and(|a| !a.eq_ignore_ascii_case(&v.alignment)) {
            continue;
        }
        let Some(g) = p.sample_groups(&v.alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&v.group)) else { continue };
        let Ok(a) = load(host, &v.alignment) else { continue };
        let key = format!("{}/{}", v.alignment, v.group);
        match draw_group(host, p, &a, &g) {
            Ok(_) => sum.updated(Kind::SectionViews, key),
            Err(e) => sum.failed(Kind::SectionViews, key, e),
        }
    }
    // The volume tables drawn here, whose corridor or ground may have
    // changed with it (B4).
    let (n, failed) = redraw_volume_tables(host, p, |t| alignment.is_none_or(|a| a.eq_ignore_ascii_case(&t.alignment)));
    for _ in 0..n {
        sum.updated(Kind::VolumeTables, "");
    }
    for f in failed {
        sum.failed(Kind::VolumeTables, f, "not updated");
    }
    super::mass_haul::redraw_mass_hauls_into(host, p, |v| alignment.is_none_or(|a| a.eq_ignore_ascii_case(&v.alignment)), sum);
    // The view frames of the alignment follow its geometry.
    super::plan_production::redraw_view_frames_into(host, p, alignment, sum);
}

/// `RD_SAMPLELINES [alignment] [NAME=] [INC=] [INCT=] [INCC=] [INCS=]
/// [LEFT=] [RIGHT=] [FROM=] [TO=] [GEOM=YES|NO] [ADD=sta,...] [DEL=sta,...]`:
/// create or change a sample line group (Road's region, Civil 3D's sample
/// line group). New groups take Road's defaults: every 10 m, at geometry
/// points, 20 m each side. Bare, it opens [`SampleLinesDialog`] (with no
/// alignments, pick one).
pub fn sample_lines(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            if let Some(d) = SampleLinesDialog::from_project(&project::current(host)?) {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let (opts, hex, rest) = split_args(args);
        let Some(alignment) = alignment_or_pick(host, "RD_SAMPLELINES", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let token = opts.iter().find(|(k, _)| k == "NAME").map(|(_, v)| v.clone());
        let groups = p.sample_groups(&alignment);
        // NAME= is a typed name of an existing group (find_named), else a
        // new group named with its `_` read as a space.
        let existing = token.as_deref().and_then(|t| {
            let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
            find_named(&names, t)
        });
        let name = match (&existing, &token) {
            (Some(i), _) => groups[*i].name.clone(),
            (None, Some(t)) => t.replace('_', " "),
            // No NAME=: a new group, `<alignment> - SL n` (the first number
            // not used by a group of this alignment, case ignored).
            (None, None) => default_group_name(&alignment, &groups),
        };
        let is_new = existing.is_none();
        let mut g = match existing {
            Some(i) => groups.into_iter().nth(i).unwrap(),
            None => civil_engine::section::SampleLines::new(&name, &alignment),
        };
        sample_opts(&mut g, &opts)?;
        // Check before saving.
        let n = g.lines(&a).map_err(|e| e.to_string())?.len();
        // Through the version history: the group is project data, so the
        // drawing's undo alone would not take the change back (a grip drag
        // on a sample line ends here too).
        let core = p.core();
        civil_engine::history::apply_files(&core, &[core.sample_group_path(&g.alignment, &g.name)], &format!("Sample lines {}", g.name), || p.save_sample_group(&g))?;
        host.push_undo(&undo_cmd("RD_SAMPLELINES"));
        let (_, views) = draw_group(host, &p, &a, &g)?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: sample line group '{}' of '{alignment}' {}: {n_line}, {} m left, {} m right{}. Saved (RD_RESTORE LAST takes it back).",
            g.name,
            if is_new { "created" } else { "updated" },
            g.left,
            g.right,
            if views > 0 { ", section views redrawn" } else { "" }
        , n_line = plural(n, "line"))));
        if views == 0 {
            next_in_job(host, "RD_SAMPLELINES");
        }
        Ok(())
    });
}

/// The default name of a new sample line group of `alignment` among its
/// `groups`: `<alignment> - SL 1`, `- SL 2`, … ([`civil_engine::names::default_name`]).
fn default_group_name(alignment: &str, groups: &[civil_engine::section::SampleLines]) -> String {
    let used: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
    civil_engine::names::default_name(alignment, civil_engine::names::SAMPLE_LINES, &used)
}

/// Apply `RD_SAMPLELINES` options (NAME aside) to group `g`.
pub(super) fn sample_opts(g: &mut civil_engine::section::SampleLines, opts: &[(String, String)]) -> Result<(), String> {
    let pos = |k: &str, x: &str| x.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{k}={x}: needs a number ≥ 0"));
    let stations = |x: &str| x.split(',').filter(|t| !t.is_empty()).map(parse_station).collect::<Result<Vec<_>, _>>();
    for (k, x) in opts {
        match k.as_str() {
            "NAME" => {}
            "INC" => {
                let v = pos(k, x)?;
                (g.inc_tangent, g.inc_curve, g.inc_spiral) = (v, v, v);
            }
            "INCT" => g.inc_tangent = pos(k, x)?,
            "INCC" => g.inc_curve = pos(k, x)?,
            "INCS" => g.inc_spiral = pos(k, x)?,
            "LEFT" => g.left = pos(k, x)?,
            "RIGHT" => g.right = pos(k, x)?,
            "FROM" => g.start = if x == "*" { None } else { Some(parse_station(x).map_err(|e| format!("FROM: {e}"))?) },
            "TO" => g.end = if x == "*" { None } else { Some(parse_station(x).map_err(|e| format!("TO: {e}"))?) },
            "GEOM" => g.at_geometry = matches!(x.to_ascii_uppercase().as_str(), "YES" | "Y" | "ON" | "1"),
            "ADD" => g.extra.extend(stations(x).map_err(|e| format!("ADD: {e}"))?),
            "DEL" => {
                let del = stations(x).map_err(|e| format!("DEL: {e}"))?;
                g.extra.retain(|s| !del.iter().any(|d| (d - s).abs() < 1e-6));
            }
            _ => return Err(format!("Unknown option '{k}' (NAME, INC, INCT, INCC, INCS, LEFT, RIGHT, FROM, TO, GEOM, ADD, DEL)")),
        }
    }
    // One line per end, so FROM=TO would make two lines at one station.
    match (g.start, g.end) {
        (Some(a), Some(b)) if b <= a => Err(format!("TO ({}) must be past FROM ({})", draw::format_station(b, 2), draw::format_station(a, 2))),
        _ => Ok(()),
    }
}

/// The dialog's text fields: `RD_SAMPLELINES` options, in dialog order.
/// INC, ADD and DEL start blank; the others show the group's values.
const SAMPLE_KEYS: [&str; 10] = ["INC", "INCT", "INCC", "INCS", "LEFT", "RIGHT", "FROM", "TO", "ADD", "DEL"];

/// Group `g`'s values for [`SAMPLE_KEYS`] (exact, so they read back the
/// same; blank FROM/TO: the alignment's ends) and GEOM.
fn sample_fields(g: &civil_engine::section::SampleLines) -> ([String; 10], bool) {
    let st = |s: Option<f64>| s.map(|x| x.to_string()).unwrap_or_default();
    let n = |x: f64| x.to_string();
    (
        [String::new(), n(g.inc_tangent), n(g.inc_curve), n(g.inc_spiral), n(g.left), n(g.right), st(g.start), st(g.end), String::new(), String::new()],
        g.at_geometry,
    )
}

/// The bare `RD_SAMPLELINES` dialog: the alignment, the group name and
/// every option, filled in from that group (or the defaults for a new one).
/// OK checks them as the typed form does, lines included, and dispatches
/// it; a refusal reopens it with the error.
///
/// The host can't refresh the fields while the dialog is open, so an OK
/// with another alignment or group name reopens it with that group's
/// values in the fields left as they were (edited ones are kept), unless
/// they are the same.
struct SampleLinesDialog {
    /// Alignments and their sample line groups.
    aligns: Vec<(Alignment, Vec<civil_engine::section::SampleLines>)>,
    align: usize,
    name: String,
    /// The name last suggested (the alignment's next `<alignment> - SL n`):
    /// a name left at it follows a change of alignment, an edited one stays.
    suggested: String,
    /// The fields as filled from the shown group.
    shown: ([String; 10], bool),
    /// The shown group, as `(alignment, name)`, for the note.
    shown_group: (usize, String),
    values: [String; 10],
    geom: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `CorridorDialog`).
    closed: bool,
}

impl SampleLinesDialog {
    /// `None` without an alignment.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<_> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let a = Alignment::new(d).ok()?;
                let groups = p.sample_groups(a.name.as_deref()?);
                Some((a, groups))
            })
            .collect();
        (!aligns.is_empty()).then(|| Self::new(aligns))
    }

    fn new(aligns: Vec<(Alignment, Vec<civil_engine::section::SampleLines>)>) -> Self {
        let mut d = Self {
            aligns,
            align: 0,
            name: String::new(),
            suggested: String::new(),
            shown: Default::default(),
            shown_group: (0, String::new()),
            values: Default::default(),
            geom: true,
            error: None,
            closed: false,
        };
        d.name = d.suggest(0);
        d.suggested = d.name.clone();
        d.shown = sample_fields(&d.group(0, &d.name));
        (d.values, d.geom) = d.shown.clone();
        d.shown_group = (0, d.name.clone());
        d
    }

    fn align_name(&self, i: usize) -> String {
        self.aligns[i].0.name.clone().unwrap_or_default()
    }

    /// The default name of a new group of alignment `i`, as the command
    /// names one given no NAME=.
    fn suggest(&self, i: usize) -> String {
        default_group_name(&self.align_name(i), &self.aligns[i].1)
    }

    /// Group `name` of alignment `i` as the command finds it, or a new one.
    fn group(&self, i: usize, name: &str) -> civil_engine::section::SampleLines {
        let (_, groups) = &self.aligns[i];
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        match find_named(&names, name) {
            Some(k) => groups[k].clone(),
            None => civil_engine::section::SampleLines::new(&name.replace('_', " "), &self.align_name(i)),
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Sample Lines").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not made: {e}"), align_h: None });
        }
        let (i, name) = &self.shown_group;
        let groups = |g: &[civil_engine::section::SampleLines]| if g.is_empty() { "none".to_string() } else { g.iter().map(|g| g.name.clone()).collect::<Vec<_>>().join(", ") };
        let shown = match self.aligns[*i].1.iter().find(|g| g.name.eq_ignore_ascii_case(name)) {
            Some(g) => format!("group '{}' of '{}'", g.name, self.align_name(*i)),
            None => format!("a new group of '{}' (Road's defaults)", self.align_name(*i)),
        };
        let extra = self.group(*i, name).extra;
        d = d.with_control(DialogControl::InfoText {
            text: format!(
                "Groups of '{}': {}. A group's name reuses it, keeping what isn't changed. The values shown are those of {shown}{}.",
                self.align_name(*i),
                groups(&self.aligns[*i].1),
                if extra.is_empty() { String::new() } else { format!(" (added now: {})", extra.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")) }
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "alignment".into(),
            label: "Alignment".into(),
            options: (0..self.aligns.len()).map(|i| self.align_name(i)).collect(),
            default_index: self.align,
        })
        .with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() });
        let labels = [
            "All increments (m)",
            "Increment on tangents (m)",
            "On curves (m)",
            "On spirals (m)",
            "Left swath (m)",
            "Right swath (m)",
            "From station",
            "To station",
            "Add stations",
            "Delete stations",
        ];
        // Text fields: blank keeps a default here (AGREED section 7, rule 4).
        let field = |j: usize| DialogControl::Text { id: SAMPLE_KEYS[j].to_lowercase(), label: labels[j].into(), default: self.values[j].clone() };
        // The spacing and swaths most runs set, then the rest under Options.
        for j in [1, 4, 5] {
            d = d.with_control(field(j));
        }
        let options = vec![
            field(0),
            DialogControl::InfoText { text: "All increments, if given, sets the three increments.".into(), align_h: None },
            field(2),
            field(3),
            field(6),
            field(7),
            DialogControl::InfoText { text: "Blank From or To: the alignment's ends.".into(), align_h: None },
            DialogControl::Checkbox { id: "geom".into(), label: "At geometry points".into(), default: self.geom },
            field(8),
            field(9),
            DialogControl::InfoText { text: "Add and Delete: stations, comma separated.".into(), align_h: None },
        ];
        let changed = [0, 2, 3, 6, 7, 8, 9].iter().any(|&j| self.values[j] != self.shown.0[j]) || self.geom != self.shown.1;
        d = d.with_control(super::dialog_rules::options_group_shown(options, self.error.is_some() || changed));
        d.submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        for (k, v) in SAMPLE_KEYS.iter().zip(&mut self.values) {
            match values.get(&k.to_lowercase()) {
                // As the typed form reads a value: no spaces.
                Some(DialogValue::Text(t)) => *v = t.split_whitespace().collect(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("geom") {
            self.geom = *b;
        }
        // A name left at the suggestion made for another alignment follows
        // the change: refill it and let the user check it.
        let fresh = self.suggest(self.align);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("the name now suggests '{}' for '{}'; check it", self.name, self.align_name(self.align)));
        }
        // As the command reads NAME=: `_` for a space. Blank, or the
        // suggestion, is the command's own default: NAME= is left out, so
        // the line names the group as the command would (an alignment
        // name with a real `_` could not ride in NAME=).
        let under = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
        let default = self.name.is_empty() || self.name == fresh;
        let name = if default { fresh.clone() } else { under(&self.name) };
        let base = self.group(self.align, &name);
        let new = sample_fields(&base);
        if new != self.shown {
            // The fields were another group's: refill the untouched ones.
            let mut changed = false;
            for ((v, o), n) in self.values.iter_mut().zip(&self.shown.0).zip(&new.0) {
                if v == o && o != n {
                    v.clone_from(n);
                    changed = true;
                }
            }
            if self.geom == self.shown.1 && self.shown.1 != new.1 {
                self.geom = new.1;
                changed = true;
            }
            self.shown = new;
            self.shown_group = (self.align, name.clone());
            if changed {
                return Err(format!("the fields now show the values of {}; check them", if self.aligns[self.align].1.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) { format!("group '{name}'") } else { "a new group".into() }));
            }
        }
        self.shown_group = (self.align, name.clone());
        let mut opts = Vec::new();
        if !default {
            opts.push(("NAME".to_string(), under(&name)));
        }
        for (k, v) in SAMPLE_KEYS.iter().zip(&self.values) {
            let inc_given = !self.values[0].is_empty();
            match *k {
                "INC" | "ADD" | "DEL" if v.is_empty() => {}
                "INCT" | "INCC" | "INCS" if inc_given => {}
                "FROM" | "TO" if v.is_empty() => opts.push((k.to_string(), "*".into())),
                _ => opts.push((k.to_string(), v.clone())),
            }
            if *k == "TO" {
                opts.push(("GEOM".into(), if self.geom { "YES" } else { "NO" }.into()));
            }
        }
        let mut g = base;
        sample_opts(&mut g, &opts)?;
        g.lines(&self.aligns[self.align].0).map_err(|e| e.to_string())?;
        // The line carries the alignment as its trailing words.
        if let Some(e) = rest_name_refusal("alignment", &self.align_name(self.align)) {
            return Err(e);
        }
        let mut line = vec!["RD_SAMPLELINES".to_string()];
        line.extend(opts.iter().map(|(k, v)| format!("{k}={v}")));
        line.push(self.align_name(self.align));
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for SampleLinesDialog {
    /// Hunt (pattern 1): the suggested name and the untouched fields follow the alignment, in the open dialog. It took an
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
            Some(e) => format!("RD_SAMPLELINES  {e}. Fix the values:"),
            None => "RD_SAMPLELINES  Sample lines:".into(),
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

/// `RD_SECTIONVIEWS [alignment] [GROUP=] [COLS=] [VEXAG=] [HGRID=] [VGRID=]`:
/// one section view per sample line, with every surface of the project
/// (Civil 3D's Create Multiple Section Views), laid out in rows from the
/// picked lower-left corner of the first view. They follow surface changes.
/// Bare, it opens [`SectionViewsDialog`] (with no alignments, pick one).
pub fn section_views(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            if let Some(d) = SectionViewsDialog::from_project(&project::current(host)?) {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let (mut opts, hex, rest) = split_args(args);
        let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
        if hex.is_none() && rest.is_empty() {
            // Enter instead of the corner keeps an existing layout's place.
            project::current(host)?;
            let mut args = opts_text(&opts);
            if let Some(at) = &at {
                args = format!("{args} AT={at}").trim().to_owned();
            }
            let pick = PickAlignmentThenPoint::new("RD_SECTIONVIEWS", args, "Pick the lower-left corner of the first section view, Enter to keep a drawn layout in place:", at.is_some());
            PickAlignmentThenPoint { enter_skips_point: true, ..pick }.start(host);
            return Ok(());
        }
        let picked = hex.is_some();
        let Some(alignment) = alignment_or_pick(host, "RD_SECTIONVIEWS", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let given = opts.clone();
        let g = sample_group(&p, &alignment, &mut opts)?;
        let mut views = p.section_views();
        let old = views.iter().position(|v| v.alignment.eq_ignore_ascii_case(&alignment) && v.group.eq_ignore_ascii_case(&g.name));
        let mut v = old.map(|i| views[i].clone()).unwrap_or_else(|| crate::sview::SectionViews::new(&alignment, &g.name, [0.0, 0.0]));
        view_opts(&mut v, &opts)?;
        match at {
            Some(at) => {
                // Both spellings: AT=x,y as the other commands take it, and
                // the pick's AT=x:y (a point-like token would be picked again).
                v.origin = at_xy(&at)?;
            }
            // A new layout needs a corner; an existing one keeps its own.
            None if old.is_none() && picked => return Err(format!("'{alignment}' has no section views yet: pick their corner (Enter only keeps a drawn layout in place).")),
            None if old.is_none() => {
                host.start_interactive(crate::commands::polished(Box::new(PickSectionOrigin { args: format!("{} {alignment}", opts_text(&given)).trim().to_owned(), width: Some(g.left + g.right) })));
                return Ok(());
            }
            None => {}
        }
        match old {
            Some(i) => views[i] = v,
            None => views.push(v),
        }
        p.save_section_views(&views)?;
        host.push_undo(&undo_cmd("RD_SECTIONVIEWS"));
        let (n, _) = draw_group(host, &p, &a, &g)?;
        host.bump_geometry();
        host.set_dirty();
        // The surfaces the views cut: every one but the volume surfaces.
        let surfaces = p.surfaces().iter().filter(|s| !s.definition.is_volume()).count();
        host.push_info(&format!(
            "Civil-OCS: {n_section_view} of '{alignment}/{}' with {surfaces_surface}.{}",
            g.name,
            if surfaces == 0 { format!(" {}", Need::Surface.line()) } else { String::new() }
        , surfaces_surface = plural(surfaces, "surface"), n_section_view = plural(n, "section view")));
        next_in_job(host, "RD_SECTIONVIEWS");
        Ok(())
    });
}

/// Apply `RD_SECTIONVIEWS` layout options (GROUP and AT taken out) to `v`.
fn view_opts(v: &mut crate::sview::SectionViews, opts: &[(String, String)]) -> Result<(), String> {
    let num = |k: &str, x: &str| x.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={x}: needs a positive number"));
    // A tiny grid would draw millions of lines; the stored layouts are
    // bounded the same way (SectionViews::drawable).
    let grid = |k: &str, x: &str| {
        x.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= crate::pview::MIN_GRID)
            .ok_or_else(|| format!("{k}={x}: needs a number of at least {} m", crate::pview::MIN_GRID))
    };
    for (k, x) in opts {
        match k.as_str() {
            "COLS" => v.columns = x.parse().ok().filter(|c| *c > 0).ok_or_else(|| format!("COLS={x}: needs a whole number > 0"))?,
            "VEXAG" => v.vexag = num(k, x)?,
            "HGRID" => v.hgrid = grid(k, x)?,
            "VGRID" => v.vgrid = grid(k, x)?,
            _ => return Err(format!("Unknown option '{k}' (GROUP, COLS, VEXAG, HGRID, VGRID)")),
        }
    }
    Ok(())
}

/// The dialog's text fields: `RD_SECTIONVIEWS` options, in dialog order.
const VIEW_KEYS: [&str; 4] = ["COLS", "VEXAG", "HGRID", "VGRID"];

fn view_fields(v: &crate::sview::SectionViews) -> [String; 4] {
    [v.columns.to_string(), v.vexag.to_string(), v.hgrid.to_string(), v.vgrid.to_string()]
}

/// The bare `RD_SECTIONVIEWS` dialog: the alignment, its sample line group
/// and the layout, filled in as the command would take them (the drawn
/// layout's values, or the defaults for a new one). OK checks them as the
/// typed form does, then asks for the corner of the first view (Enter
/// redraws a drawn layout in place); a refusal reopens it with the error.
///
/// The host can't refresh a Choice's options while the dialog is open, so
/// an OK with another alignment reopens it with that alignment's groups,
/// and the untouched fields refilled for its layout (edited ones are kept);
/// another group does the same when its layout's values differ.
struct SectionViewsDialog {
    /// Alignment names and their sample line group names.
    aligns: Vec<(String, Vec<String>)>,
    /// The drawn layouts.
    layouts: Vec<crate::sview::SectionViews>,
    align: usize,
    group: usize,
    /// The fields as filled for `shown_at` (alignment, group).
    shown: [String; 4],
    shown_at: (usize, usize),
    values: [String; 4],
    error: Option<String>,
    /// After OK: the line's options and alignment, waiting for the corner.
    corner: Option<String>,
    /// Per alignment, per group: a view's width (left + right swath), for
    /// the corner pick's preview. Empty: the corner mark alone.
    widths: Vec<Vec<f64>>,
    /// OK or Cancel was given (see `CorridorDialog`).
    closed: bool,
}

impl SectionViewsDialog {
    /// `None` without an alignment.
    fn from_project(p: &Project) -> Option<Self> {
        let mut widths = Vec::new();
        let aligns: Vec<_> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let name = Alignment::new(d).ok()?.name?;
                let groups = p.sample_groups(&name);
                widths.push(groups.iter().map(|g| g.left + g.right).collect());
                Some((name, groups.into_iter().map(|g| g.name).collect()))
            })
            .collect();
        (!aligns.is_empty()).then(|| {
            let mut d = Self::new(aligns, p.section_views());
            d.widths = widths;
            d
        })
    }

    fn new(aligns: Vec<(String, Vec<String>)>, layouts: Vec<crate::sview::SectionViews>) -> Self {
        // Start on the first group of any alignment (the first alignment may have none).
        let align = aligns.iter().position(|a| !a.1.is_empty()).unwrap_or(0);
        let mut d = Self { aligns, layouts, align, group: 0, shown: Default::default(), shown_at: (align, 0), values: Default::default(), error: None, corner: None, widths: Vec::new(), closed: false };
        d.shown = view_fields(&d.layout(align, 0));
        d.values = d.shown.clone();
        d
    }

    /// Every group of every alignment, as (alignment, group) indices, in
    /// the order of the dialog's one group list.
    fn all_groups(&self) -> Vec<(usize, usize)> {
        self.aligns.iter().enumerate().flat_map(|(i, a)| (0..a.1.len()).map(move |g| (i, g))).collect()
    }

    fn group_name(&self, i: usize, g: usize) -> Option<&str> {
        self.aligns[i].1.get(g).map(String::as_str)
    }

    /// The drawn layout of group `g` of alignment `i`.
    fn drawn(&self, i: usize, g: usize) -> Option<&crate::sview::SectionViews> {
        let (a, group) = (&self.aligns[i].0, self.group_name(i, g)?);
        self.layouts.iter().find(|v| v.alignment.eq_ignore_ascii_case(a) && v.group.eq_ignore_ascii_case(group))
    }

    /// That layout as the command finds it, or a new one.
    fn layout(&self, i: usize, g: usize) -> crate::sview::SectionViews {
        self.drawn(i, g).cloned().unwrap_or_else(|| crate::sview::SectionViews::new(&self.aligns[i].0, self.group_name(i, g).unwrap_or_default(), [0.0, 0.0]))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Section Views").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        let (i, g) = self.shown_at;
        let shown = match (self.group_name(i, g), self.drawn(i, g)) {
            (Some(n), Some(_)) => format!("the drawn views of '{}/{n}'", self.aligns[i].0),
            (Some(n), None) => format!("new views of '{}/{n}' (the defaults)", self.aligns[i].0),
            (None, _) => "the defaults".into(),
        };
        let all = self.all_groups();
        // The one help line: a pick follows (AGREED section 7, rule 3).
        d.with_control(DialogControl::InfoText {
            text: format!("The values shown are those of {shown}. Pick Corner places the first view's lower-left corner (Enter there keeps drawn views in place)."),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "group".into(),
            label: "Sample line group".into(),
            options: if all.is_empty() {
                vec!["(none)".into()]
            } else {
                all.iter().map(|&(i, g)| format!("{} / {}", self.aligns[i].0, self.aligns[i].1[g])).collect()
            },
            default_index: all.iter().position(|&x| x == (self.align, self.group)).unwrap_or(0),
        })
        .with_control(DialogControl::Text { id: "cols".into(), label: "Views per row".into(), default: self.values[0].clone() })
        .with_control(DialogControl::Text { id: "vexag".into(), label: "Vertical exaggeration".into(), default: self.values[1].clone() })
        .with_control(super::dialog_rules::options_group_shown(
            vec![
                DialogControl::Text { id: "hgrid".into(), label: "Offset grid (m)".into(), default: self.values[2].clone() },
                DialogControl::Text { id: "vgrid".into(), label: "Elevation grid (m)".into(), default: self.values[3].clone() },
            ],
            self.error.is_some() || self.values[2..] != view_fields(&self.layout(self.shown_at.0, self.shown_at.1))[2..],
        ))
        .submit_label("Pick Corner")
    }

    /// Keep the submitted values, then the line's options and alignment
    /// (without the corner), or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("group") {
            if let Some(&(i, g)) = self.all_groups().get(*index) {
                (self.align, self.group) = (i, g);
            }
        }
        for (k, v) in VIEW_KEYS.iter().zip(&mut self.values) {
            match values.get(&k.to_lowercase()) {
                // As the typed form reads a value: no spaces.
                Some(DialogValue::Text(t)) => *v = t.split_whitespace().collect(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        let at = (self.align, self.group);
        if at != self.shown_at {
            let new = view_fields(&self.layout(at.0, at.1));
            let mut changed = false;
            for ((v, o), n) in self.values.iter_mut().zip(&self.shown).zip(&new) {
                if v == o && o != n {
                    v.clone_from(n);
                    changed = true;
                }
            }
            self.shown = new;
            self.shown_at = at;
            if changed {
                return Err(format!("the fields now show the values of '{}'; check them", self.group_name(at.0, at.1).unwrap_or_default()));
            }
        }
        let alignment = &self.aligns[self.align].0;
        let group = self.group_name(self.align, self.group).ok_or_else(|| Need::SampleLines.line())?;
        let mut opts = vec![("GROUP".to_string(), group.split_whitespace().collect::<Vec<_>>().join("_"))];
        for (k, v) in VIEW_KEYS.iter().zip(&self.values) {
            if v.is_empty() {
                return Err(format!("{k} needs a value"));
            }
            opts.push((k.to_string(), v.clone()));
        }
        view_opts(&mut self.layout(self.align, self.group), &opts[1..])?;
        Ok(format!("{} {alignment}", opts.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")))
    }
}

impl InteractiveCommand for SectionViewsDialog {
    /// Hunt (pattern 1): the untouched fields follow the sample line group, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["group"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match (&self.error, &self.corner) {
            (_, Some(_)) if self.drawn(self.align, self.group).is_some() => "RD_SECTIONVIEWS  Pick the lower-left corner of the first section view, Enter to keep the drawn views in place:".into(),
            (_, Some(_)) => "RD_SECTIONVIEWS  Pick the lower-left corner of the first section view:".into(),
            (Some(e), None) => format!("RD_SECTIONVIEWS  {e}. Fix the values:"),
            (None, None) => "RD_SECTIONVIEWS  Section views:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match &self.corner {
            Some(args) => CommandStep::Dispatch(format!("RD_SECTIONVIEWS {} {args}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the first view's bottom edge follows the cursor
    /// (its corner alone when the group's width is not known).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.corner.is_none() {
            return Vec::new();
        }
        let width = self.widths.get(self.align).and_then(|w| w.get(self.group)).copied();
        crate::station_pick::frame(pt, width, None, false)
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at the corner it redraws drawn views in
    /// place (new ones need the corner).
    fn on_enter(&mut self) -> CommandStep {
        match &self.corner {
            Some(args) if self.drawn(self.align, self.group).is_some() => CommandStep::Dispatch(format!("RD_SECTIONVIEWS {args}")),
            Some(_) => CommandStep::NeedPoint,
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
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
            Ok(args) => {
                self.closed = true;
                self.error = None;
                self.corner = Some(args);
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

pub(super) struct PickSectionOrigin {
    args: String,
    /// The first view's width (the group's left + right swath). Its height
    /// comes from sampling every surface, so only the near edge is shown.
    width: Option<f64>,
}

impl InteractiveCommand for PickSectionOrigin {
    fn prompt(&self) -> String {
        "RD_SECTIONVIEWS  Pick the lower-left corner of the first section view:".into()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_SECTIONVIEWS {} {}", at_token(pt), self.args))
    }
    /// The first view's bottom edge follows the cursor; the views go on to
    /// the right of it and the rows below.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, self.width, None, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::{dispatched, line, opts};
    use civil_engine::section::SampleLines;

    fn named(n: &str, sta: f64) -> Alignment {
        let mut a = line(sta);
        a.name = Some(n.into());
        a
    }

    /// "Main Road" (0 to 500) with a group 'Sample Lines' every 25 m, 15 m
    /// each side; "B" (1000 to 1500) with none.
    fn sl_dialog() -> SampleLinesDialog {
        let mut g = SampleLines::new("Sample Lines", "Main Road");
        (g.inc_tangent, g.inc_curve, g.inc_spiral, g.left, g.right) = (25.0, 25.0, 25.0, 15.0, 15.0);
        SampleLinesDialog::new(vec![(named("Main Road", 0.0), vec![g]), (named("B", 1000.0), vec![])])
    }

    fn info(def: &DialogDef) -> String {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
    }

    fn sl_submit(d: &mut SampleLinesDialog, i: usize, name: &str, set: &[(&str, &str)], geom: bool) -> CommandStep {
        let mut v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: i, text: String::new() }),
            ("name".to_string(), DialogValue::Text(name.into())),
            ("geom".to_string(), DialogValue::Bool(geom)),
        ]);
        for (k, x) in SAMPLE_KEYS.iter().zip(d.values.clone()) {
            let x = set.iter().find(|(s, _)| s == k).map_or(x, |(_, y)| y.to_string());
            v.insert(k.to_lowercase(), DialogValue::Text(x));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The alignment rides as the trailing words: = and # would read as an
    /// option or a pick.
    #[test]
    fn sample_lines_dialog_refuses_a_name_the_line_cannot_carry() {
        let mut d = SampleLinesDialog::new(vec![(named("A=B", 0.0), vec![]), (named("B", 1000.0), vec![])]);
        assert!(matches!(sl_submit(&mut d, 0, "G", &[], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    /// A group with a real underscore: typing `My_Group` fills from that
    /// group (find_named: exact first), not from a new "My Group".
    #[test]
    fn sample_lines_dialog_finds_a_group_with_an_underscore() {
        let mut g = SampleLines::new("My_Group", "Main Road");
        (g.inc_tangent, g.left) = (7.0, 9.0);
        let d = SampleLinesDialog::new(vec![(named("Main Road", 0.0), vec![g])]);
        assert_eq!(d.group(0, "My_Group").name, "My_Group");
        assert_eq!(d.group(0, "My_Group").inc_tangent, 7.0);
        // Not stored: a new group, named with spaces as the command does.
        assert_eq!(d.group(0, "Other_One").name, "Other One");
    }

    /// The name offered is a new group's, `<alignment> - SL n`; left at
    /// it (or blank) the line carries no NAME=, as the command names the
    /// group the same way, and it follows a change of alignment.
    #[test]
    fn sample_lines_dialog_suggests_the_alignments_next_group_name() {
        let mut d = sl_dialog();
        assert_eq!(d.name, "Main Road - SL 1");
        // A new group: the defaults are shown.
        assert_eq!(d.values[1..6], ["10", "10", "10", "20", "20"].map(String::from));
        let l = dispatched(sl_submit(&mut d, 0, "Main Road - SL 1", &[], true));
        assert_eq!(l, "RD_SAMPLELINES INCT=10 INCC=10 INCS=10 LEFT=20 RIGHT=20 FROM=* TO=* GEOM=YES Main Road");
        let mut d = sl_dialog();
        let l = dispatched(sl_submit(&mut d, 0, "", &[], true));
        assert_eq!(l, "RD_SAMPLELINES INCT=10 INCC=10 INCS=10 LEFT=20 RIGHT=20 FROM=* TO=* GEOM=YES Main Road");
        // B, with the suggestion left: refilled for B and reopened.
        let mut d = sl_dialog();
        assert!(matches!(sl_submit(&mut d, 1, "Main Road - SL 1", &[], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now suggests 'B - SL 1'"), "{:?}", d.error);
        assert_eq!(d.name, "B - SL 1");
        let l = dispatched(sl_submit(&mut d, 1, "B - SL 1", &[], true));
        assert_eq!(l, "RD_SAMPLELINES INCT=10 INCC=10 INCS=10 LEFT=20 RIGHT=20 FROM=* TO=* GEOM=YES B");
        // A group named like a default (in any case) moves the number on.
        let mut g = SampleLines::new("main road - sl 1", "Main Road");
        g.left = 7.0;
        let d = SampleLinesDialog::new(vec![(named("Main Road", 0.0), vec![g])]);
        assert_eq!(d.name, "Main Road - SL 2");
    }

    #[test]
    fn sample_lines_dialog() {
        // Typing an existing group's name fills from it (reopened once
        // for a look); OK as shown states everything.
        let mut d = sl_dialog();
        assert!(d.modal_dialog().is_some());
        assert!(matches!(sl_submit(&mut d, 0, "Sample Lines", &[], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("the fields now show the values of"), "{:?}", d.error);
        assert_eq!(d.values[1..6], ["25", "25", "25", "15", "15"].map(String::from));
        // The same, settled on that group, for the rest.
        let on_sample_lines = || {
            let mut d = sl_dialog();
            assert!(matches!(sl_submit(&mut d, 0, "Sample Lines", &[], true), CommandStep::NeedPoint));
            d
        };
        let l = dispatched(sl_submit(&mut d, 0, "Sample Lines", &[], true));
        assert_eq!(l, "RD_SAMPLELINES NAME=Sample_Lines INCT=25 INCC=25 INCS=25 LEFT=15 RIGHT=15 FROM=* TO=* GEOM=YES Main Road");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // The line reads back to the same group.
        let (o, _, rest) = split_args(l.strip_prefix("RD_SAMPLELINES ").unwrap());
        assert_eq!(rest, "Main Road");
        let mut g = SampleLines::new("Sample Lines", "Main Road");
        sample_opts(&mut g, &o).unwrap();
        assert_eq!((g.inc_curve, g.left, g.start, g.at_geometry), (25.0, 15.0, None, true));
        // Edits: INC replaces the three, a range, GEOM off, stations added.
        let mut d = on_sample_lines();
        let l = dispatched(sl_submit(&mut d, 0, " Sample  Lines ", &[("INC", " 2 0"), ("FROM", "0+100"), ("TO", "400"), ("ADD", "150.5,155")], false));
        assert_eq!(l, "RD_SAMPLELINES NAME=Sample_Lines INC=20 LEFT=15 RIGHT=15 FROM=0+100 TO=400 GEOM=NO ADD=150.5,155 Main Road");
        // Bad values reopen with the error and the values kept, lines checked too.
        for (k, x, want) in [("LEFT", "-1", "LEFT=-1: needs a number ≥ 0"), ("INCT", "x", "INCT=x"), ("FROM", "abc", "FROM: 'abc' is not a station"), ("ADD", "1,z", "ADD: 'z'"), ("FROM", "450", "")] {
            let mut d = on_sample_lines();
            let to = if x == "450" { "100" } else { "" };
            assert!(matches!(sl_submit(&mut d, 0, "Sample Lines", &[(k, x), ("TO", to)], true), CommandStep::NeedPoint), "{k}={x}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(want), "{k}={x}: {e}");
            assert!(d.prompt().contains("Fix the values"));
            assert!(info(&d.modal_dialog().expect("reopened")).starts_with("Not made: "));
            assert_eq!(d.values[SAMPLE_KEYS.iter().position(|s| *s == k).unwrap()], x);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // FROM=TO would be two lines at one station: refused, as the
        // corridor's range is.
        let mut d = on_sample_lines();
        assert!(matches!(sl_submit(&mut d, 0, "Sample Lines", &[("FROM", "250"), ("TO", "250")], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("TO (0+250.00) must be past FROM (0+250.00)"), "{:?}", d.error);
        let mut g = SampleLines::new("Sample Lines", "Main Road");
        assert!(sample_opts(&mut g, &opts("FROM=250 TO=250")).unwrap_err().contains("must be past FROM"));
        // Alignment change: B has no group, so the untouched fields take
        // the defaults (the edited LEFT is kept) and it reopens; the next
        // OK makes B's group.
        let mut d = on_sample_lines();
        assert!(matches!(sl_submit(&mut d, 1, "Sample Lines", &[("LEFT", "12")], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("a new group"), "{:?}", d.error);
        assert_eq!(d.values[1..6], ["10", "10", "10", "12", "20"].map(String::from));
        assert!(info(&d.modal_dialog().unwrap()).contains("a new group of 'B'"));
        let l = dispatched(sl_submit(&mut d, 1, "Sample Lines", &[], true));
        assert_eq!(l, "RD_SAMPLELINES NAME=Sample_Lines INCT=10 INCC=10 INCS=10 LEFT=12 RIGHT=20 FROM=* TO=* GEOM=YES B");
        // A new name on the same alignment: the same, as defaults differ.
        let mut d = on_sample_lines();
        assert!(matches!(sl_submit(&mut d, 0, "Other", &[], true), CommandStep::NeedPoint));
        assert_eq!(d.values[4], "20");
        // Cancel: nothing dispatched, closed.
        let mut d = sl_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }
    /// "Main Road" with groups 'Sample Lines' (drawn: 3 per row, VEXAG 10)
    /// and 'Other'; "B" with 'Other'; "C" with none.
    fn sv_dialog() -> SectionViewsDialog {
        let mut v = crate::sview::SectionViews::new("Main Road", "Sample Lines", [5.0, 6.0]);
        (v.columns, v.vexag) = (3, 10.0);
        SectionViewsDialog::new(
            vec![("Main Road".into(), vec!["Sample Lines".into(), "Other".into()]), ("B".into(), vec!["Other".into()]), ("C".into(), vec![])],
            vec![v],
        )
    }

    /// Submit with group `g` of alignment `i` chosen in the one group list.
    fn sv_submit(d: &mut SectionViewsDialog, i: usize, g: usize, set: &[(&str, &str)]) -> CommandStep {
        let index = d.all_groups().iter().position(|&x| x == (i, g)).unwrap_or(usize::MAX);
        let mut v = std::collections::HashMap::from([("group".to_string(), DialogValue::Choice { index, text: String::new() })]);
        for (k, x) in VIEW_KEYS.iter().zip(d.values.clone()) {
            let x = set.iter().find(|(s, _)| s == k).map_or(x, |(_, y)| y.to_string());
            v.insert(k.to_lowercase(), DialogValue::Text(x));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn section_views_dialog() {
        // Filled from the drawn layout; OK asks for the corner, which
        // dispatches with AT=, or Enter redraws in place.
        let mut d = sv_dialog();
        assert!(d.modal_dialog().is_some());
        assert_eq!(d.values, ["3", "10", "5", "1"].map(String::from));
        assert!(matches!(sv_submit(&mut d, 0, 0, &[("HGRID", " 1 0")]), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert!(d.prompt().contains("Enter to keep"), "{}", d.prompt());
        let l = dispatched(d.on_point([100.0, 200.5, 0.0]));
        assert_eq!(l, "RD_SECTIONVIEWS AT=100:200.5 GROUP=Sample_Lines COLS=3 VEXAG=10 HGRID=10 VGRID=1 Main Road");
        // The line reads back: the typed form takes AT out, then the group.
        let (mut o, hex, rest) = split_args(l.strip_prefix("RD_SECTIONVIEWS ").unwrap());
        assert_eq!((hex, rest.as_str()), (None, "Main Road"));
        o.retain(|(k, _)| k != "AT" && k != "GROUP");
        let mut v = crate::sview::SectionViews::new("Main Road", "Sample Lines", [0.0, 0.0]);
        view_opts(&mut v, &o).unwrap();
        assert_eq!((v.columns, v.vexag, v.hgrid, v.vgrid), (3, 10.0, 10.0, 1.0));
        let mut d = sv_dialog();
        sv_submit(&mut d, 0, 0, &[]);
        assert_eq!(dispatched(d.on_enter()), "RD_SECTIONVIEWS GROUP=Sample_Lines COLS=3 VEXAG=10 HGRID=5 VGRID=1 Main Road");
        // Bad values reopen with the error, the values kept.
        for (k, x, want) in [("COLS", "0", "COLS=0: needs a whole number > 0"), ("COLS", "2.5", "COLS=2.5"), ("VEXAG", "-1", "VEXAG=-1: needs a positive number"), ("VGRID", "x", "VGRID=x"), ("HGRID", "", "HGRID needs a value")] {
            let mut d = sv_dialog();
            assert!(matches!(sv_submit(&mut d, 0, 0, &[(k, x)]), CommandStep::NeedPoint), "{k}={x}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(want), "{k}={x}: {e}");
            assert!(d.prompt().contains("Fix the values"));
            assert!(info(&d.modal_dialog().expect("reopened")).starts_with("Not drawn: "));
            assert_eq!(d.values[VIEW_KEYS.iter().position(|s| *s == k).unwrap()], x);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // Another alignment's group: reopens with the untouched fields
        // refilled with the defaults and the edited VGRID kept. One list
        // holds every alignment's groups.
        let mut d = sv_dialog();
        assert!(matches!(sv_submit(&mut d, 1, 0, &[("VGRID", "2")]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Other'"), "{:?}", d.error);
        assert_eq!(d.values, ["5", "1", "5", "2"].map(String::from));
        let def = d.modal_dialog().unwrap();
        let groups: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "group" => Some((options.clone(), *default_index)),
            _ => None,
        }).collect();
        assert_eq!(groups, [(vec!["Main Road / Sample Lines".to_string(), "Main Road / Other".into(), "B / Other".into()], 2)]);
        // The next OK goes on; a new layout's corner can't be skipped.
        assert!(matches!(sv_submit(&mut d, 1, 0, &[]), CommandStep::NeedPoint));
        assert!(!d.prompt().contains("Enter"), "{}", d.prompt());
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert_eq!(dispatched(d.on_point([0.0, 0.0, 0.0])), "RD_SECTIONVIEWS AT=0:0 GROUP=Other COLS=5 VEXAG=1 HGRID=5 VGRID=2 B");
        // The first alignment without groups: the list starts on the
        // first alignment that has one.
        let d = SectionViewsDialog::new(vec![("A".into(), vec![]), ("B".into(), vec!["SL".into()])], vec![]);
        assert_eq!((d.align, d.group), (1, 0));
        // Another group of the same alignment with other values: refilled.
        let mut d = sv_dialog();
        assert!(matches!(sv_submit(&mut d, 0, 1, &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Other'"));
        assert_eq!(d.values[..2], ["5", "1"].map(String::from));
        // No sample lines at all: refused.
        let mut d = SectionViewsDialog::new(vec![("C".into(), vec![])], vec![]);
        sv_submit(&mut d, 0, 0, &[]);
        assert_eq!(d.error.as_deref(), Some("Create a sample line group first: Road Design › Cross Sections › Sample Lines."));
        // Cancel: nothing dispatched, closed.
        let mut d = sv_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint));
    }

    /// "Main Road": groups 'SL' and 'Every 10', corridors 'Main' (target
    /// "Existing Ground") and 'Alt' (target "Lidar"); "B": group 'SL',
    /// corridor 'Alt' (no target); "C": nothing. Surfaces "Lidar",
    /// "Existing Ground" and "Survey".
    fn vol_dialog() -> VolumesDialog {
        let al = |n: &str, g: &[&str], c: &[(&str, Option<&str>)]| VolAlign {
            name: n.into(),
            groups: g.iter().map(|s| s.to_string()).collect(),
            corridors: c.iter().map(|(c, s)| (c.to_string(), s.map(str::to_owned))).collect(),
        };
        VolumesDialog::new(
            vec![
                al("Main Road", &["SL", "Every 10"], &[("Main", Some("Existing Ground")), ("Alt", Some("Lidar"))]),
                al("B", &["SL"], &[("Alt", None)]),
                al("C", &[], &[]),
            ],
            vec!["Lidar".into(), "Existing Ground".into(), "Survey".into()],
        )
    }

    fn vol_submit(d: &mut VolumesDialog, i: usize, g: usize, c: usize, s: usize) -> CommandStep {
        let ch = |index| DialogValue::Choice { index, text: String::new() };
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), ch(i)),
            ("group".to_string(), ch(g)),
            ("corridor".to_string(), ch(c)),
            ("surf".to_string(), ch(s)),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn volumes_dialog() {
        // Filled as the typed form resolves them: the corridor's target.
        let mut d = vol_dialog();
        assert_eq!((d.align, d.group, d.corridor, d.surf), (0, 0, 0, 1));
        let def = d.modal_dialog().unwrap();
        assert!(info(&def).contains("corridors of 'Main Road'"), "{}", info(&def));
        // OK: the typed form, names with spaces as _.
        assert_eq!(dispatched(vol_submit(&mut d, 0, 1, 0, 1)), "RD_VOLUMES GROUP=Every_10 CORRIDOR=Main SURF=Existing_Ground Main Road");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Another corridor with the surface untouched: its target, reopened.
        let mut d = vol_dialog();
        assert!(matches!(vol_submit(&mut d, 0, 0, 1, 1), CommandStep::NeedPoint));
        assert_eq!((d.corridor, d.surf), (1, 0));
        assert!(d.error.as_deref().unwrap().contains("'Lidar', the target of 'Alt'"));
        assert!(info(&d.modal_dialog().unwrap()).starts_with("Not calculated:"));
        assert_eq!(dispatched(vol_submit(&mut d, 0, 0, 1, 0)), "RD_VOLUMES GROUP=SL CORRIDOR=Alt SURF=Lidar Main Road");
        // A surface chosen by hand is kept when the corridor changes.
        let mut d = vol_dialog();
        assert_eq!(dispatched(vol_submit(&mut d, 0, 0, 1, 2)).split_whitespace().nth(3), Some("SURF=Survey"));

        // Another alignment: its lists, same names kept, untouched surface
        // follows its corridor (no target: the first); then OK.
        let mut d = vol_dialog();
        assert!(matches!(vol_submit(&mut d, 1, 1, 1, 1), CommandStep::NeedPoint));
        assert_eq!((d.align, d.group, d.corridor, d.surf), (1, 0, 0, 0));
        assert!(d.error.as_deref().unwrap().contains("those of 'B'"));
        let def = d.modal_dialog().unwrap();
        assert!(info(&def).contains("those of 'B'"));
        let choices: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } => Some((id.clone(), options.len(), *default_index)),
            _ => None,
        })
        .collect();
        assert_eq!(choices, [("alignment".into(), 3, 1), ("group".into(), 1, 0), ("corridor".into(), 1, 0), ("surf".into(), 3, 0)]);
        assert_eq!(dispatched(vol_submit(&mut d, 1, 0, 0, 0)), "RD_VOLUMES GROUP=SL CORRIDOR=Alt SURF=Lidar B");

        // Refusals reopen with the typed form's error.
        let mut d = vol_dialog();
        vol_submit(&mut d, 2, 0, 0, 0);
        assert!(matches!(vol_submit(&mut d, 2, 0, 0, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Create a sample line group for 'C' first: Road Design › Cross Sections › Sample Lines."));
        assert!(d.modal_dialog().is_some());
        let mut d = VolumesDialog::new(vec![VolAlign { name: "A".into(), groups: vec!["SL".into()], corridors: vec![] }], vec!["EG".into()]);
        vol_submit(&mut d, 0, 0, 0, 0);
        assert_eq!(d.error.as_deref(), Some("Create a corridor for 'A' first: Road Design › Corridors › Create Corridor."));
        let mut d = VolumesDialog::new(vec![VolAlign { name: "A".into(), groups: vec!["SL".into()], corridors: vec![("K".into(), None)] }], vec![]);
        vol_submit(&mut d, 0, 0, 0, 0);
        assert_eq!(d.error.as_deref(), Some("Create a surface first: Survey & Ground › Surfaces › New Surface › Create Surface."));
        // Fixed, it goes on.
        d.surfaces.push("EG".into());
        assert_eq!(dispatched(vol_submit(&mut d, 0, 0, 0, 0)), "RD_VOLUMES GROUP=SL CORRIDOR=K SURF=EG A");

        // Cancel: nothing dispatched.
        let mut d = vol_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A flat surface at z = 1, for the volume tests.
    fn vol_surface(name: &str) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// A real project whose names carry `_` exactly as the dialog sends
    /// them: surface `old_ground` (with "Old Ground" too, so exact must
    /// count first), sample group `SL_1` and corridor `Main_Road` on
    /// "Main Road"; "B" has group `SL_2` and corridor `B_Road`. Both
    /// target `old_ground`, with profile FG and composer copy Road.
    fn vol_project(tag: &str) -> (Project, Alignment) {
        use civil_engine::corridor::CorridorData;
        use civil_engine::profile::{Pvi, ProfileData, Source};
        use civil_engine::section::SampleLines;
        let p = crate::project::tests::temp_project(tag);
        p.save_surface(&vol_surface("old_ground")).unwrap();
        p.save_surface(&vol_surface("Old Ground")).unwrap();
        crate::project::tests::save_composer_copy(&p, "Road");
        let mut main = None;
        for (name, sta, group, corridor) in [("Main Road", 0.0, "SL_1", "Main_Road"), ("B", 1000.0, "SL_2", "B_Road")] {
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
            let data = AlignmentData { name: Some(name.into()), sta_start: Some(sta), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
            p.save_alignment(&data).unwrap();
            if name == "Main Road" {
                main = Some(Alignment::new(&data).unwrap());
            }
            let prof = ProfileData {
                name: "FG".into(),
                alignment: name.into(),
                desc: None,
                source: Source::Layout,
                pvis: vec![Pvi::new(sta, 1.0), Pvi::new(sta + 100.0, 1.0)],
                ..Default::default()
            };
            p.save_profile(&prof).unwrap();
            p.save_sample_group(&SampleLines::new(group, name)).unwrap();
            let c = CorridorData {
                name: corridor.into(),
                alignment: name.into(),
                profile: "FG".into(),
                assembly: "Road".into(),
                surface: Some("old_ground".into()),
                start: None,
                end: None,
                frequency: 10.0,
                targets: vec![],
                elevation_targets: vec![],
                regions: vec![],
                slots: Default::default(),
                curve_frequency: None,
            };
            p.save_corridor(&c).unwrap();
        }
        (p, main.unwrap())
    }

    /// A slot widening the pavement changes the earthwork volumes, as it does
    /// the built corridor (the slots used to be ignored here).
    #[test]
    fn volumes_honour_the_corridor_slots() {
        use civil_engine::alignment::build::{from_pis, Pi};
        let (p, a) = vol_project("volslot");
        crate::project::tests::save_composer_copy(&p, "Lane Road");
        let pis = [Pi::new(Point::new(0.0, 5.0), None), Pi::new(Point::new(100.0, 5.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Edge".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut c = p.corridors().into_iter().find(|c| c.name == "Main_Road").unwrap();
        c.assembly = "Lane Road".into();
        p.save_corridor(&c).unwrap();
        let total = |p: &Project| -> f64 {
            let run = volume_calc(p, &a, "Main Road".into(), opts("GROUP=SL_1 CORRIDOR=Main_Road SURF=old_ground"), None).unwrap();
            run.rows.iter().map(|r| r.cut + r.fill).sum()
        };
        let before = total(&p);
        crate::corridor_watch::tests::edge_slot(&mut c);
        p.save_corridor(&c).unwrap();
        let after = total(&p);
        assert!((after - before).abs() > 1e-6, "slot ignored: {before} vs {after}");
    }

    /// The `_` fixes on a real project, end to end: the typed form resolves
    /// `old_ground`, `Main_Road` and a group with `_` (it used to read
    /// `old ground`), and the dialog's dispatched line is accepted by it.
    #[test]
    fn volumes_dialog_underscore_names() {
        let (p, a) = vol_project("volunderscore");
        // The typed form, as the dialog sends it: exact names count first.
        let run = volume_calc(&p, &a, "Main Road".into(), opts("GROUP=SL_1 CORRIDOR=Main_Road SURF=old_ground"), None).unwrap();
        assert_eq!((run.corridor.as_str(), run.group.as_str(), run.surface.as_str()), ("Main_Road", "SL_1", "old_ground"));
        assert!(!run.rows.is_empty());
        // Typed forms unchanged: no options still resolves the only ones.
        let run = volume_calc(&p, &a, "Main Road".into(), Vec::new(), None).unwrap();
        assert_eq!((run.corridor.as_str(), run.group.as_str(), run.surface.as_str()), ("Main_Road", "SL_1", "old_ground"));
        // The dialog is filled from the same resolution and gets past it.
        // It starts on the first alignment (B): switching to "Main Road"
        // keeps the submitted choices where it has those names and
        // reopens; the next OK dispatches a line the typed form accepts.
        let mut d = VolumesDialog::from_project(&p, "RD_VOLUMES").unwrap();
        let bi = d.aligns.iter().position(|x| x.name == "B").unwrap();
        let mi = d.aligns.iter().position(|x| x.name == "Main Road").unwrap();
        let gi = d.aligns[mi].groups.iter().position(|g| g == "SL_1").unwrap();
        let ci = d.aligns[mi].corridors.iter().position(|c| c.0 == "Main_Road").unwrap();
        let si = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        assert_eq!((d.align, bi), (bi, 0), "B sorts first");
        assert!(matches!(vol_submit(&mut d, mi, gi, ci, si), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("those of 'Main Road'"), "{:?}", d.error);
        let line = dispatched(vol_submit(&mut d, mi, 0, 0, si));
        assert_eq!(line, "RD_VOLUMES GROUP=SL_1 CORRIDOR=Main_Road SURF=old_ground Main Road");
        let (o, _, rest) = split_args(line.strip_prefix("RD_VOLUMES ").unwrap());
        assert_eq!(rest, "Main Road");
        volume_calc(&p, &a, rest, o, None).unwrap();

        // Submitted choices kept on an alignment change the other way: B
        // lacks both names, so its first group and corridor, and it says
        // so; the next OK calculates on B.
        let mut d = VolumesDialog::from_project(&p, "RD_VOLUMES").unwrap();
        vol_submit(&mut d, mi, gi, ci, si);
        assert!(matches!(vol_submit(&mut d, bi, 0, 0, si), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("those of 'B'"), "{:?}", d.error);
        assert_eq!((d.aligns[d.align].groups[d.group].as_str(), d.aligns[d.align].corridors[d.corridor].0.as_str()), ("SL_2", "B_Road"));
        let line = dispatched(vol_submit(&mut d, bi, 0, 0, si));
        assert_eq!(line, "RD_VOLUMES GROUP=SL_2 CORRIDOR=B_Road SURF=old_ground B");
        let (o, _, rest) = split_args(line.strip_prefix("RD_VOLUMES ").unwrap());
        let b = Alignment::new(&p.alignment("B").unwrap()).unwrap();
        volume_calc(&p, &b, rest, o, None).unwrap();
    }

    /// A corridor on an old assembly is refused by the volume and quantity
    /// paths (both go through `corridor_inputs`), naming the corridor and the
    /// old assembly as `RD_CORRIDOR` does.
    #[test]
    fn volumes_and_quantities_refuse_an_old_assembly() {
        let (p, a) = vol_project("volold");
        // The corridor now points at an old assembly file only.
        let mut c = p.corridors().into_iter().find(|c| c.name == "Main_Road").unwrap();
        c.assembly = "Old Road".into();
        p.save_corridor(&c).unwrap();
        let old = civil_engine::corridor::Assembly::basic("Old Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0);
        std::fs::create_dir_all(p.dir.join("assembly")).unwrap();
        std::fs::write(p.dir.join("assembly").join("Old Road.json"), serde_json::to_string(&old).unwrap()).unwrap();
        let want = |e: String| {
            assert!(e.contains("Corridor 'Main_Road'") && e.contains("old assembly 'Old Road'") && e.contains("RD_COMPOSER"), "{e}");
        };
        want(volume_calc(&p, &a, "Main Road".into(), Vec::new(), None).err().expect("old assembly built"));
        let opts = vec![("GROUP".to_string(), "SL_1".to_string()), ("CORRIDOR".to_string(), "Main_Road".to_string())];
        want(quantities_calc(&p, &a, "Main Road".into(), opts).err().expect("old assembly built"));
    }

    // --- RD_VOLUMETABLE dialog ---

    fn table_dialog() -> VolumesDialog {
        let mut d = vol_dialog();
        d.command = "RD_VOLUMETABLE";
        d
    }

    /// RD_MASSHAUL's dialog: the RD_VOLUMES fields plus name, swell,
    /// shrink and free haul; OK goes on to the corner and one Dispatch
    /// carries every option; a bad factor reopens it; Enter at the corner
    /// keeps a recorded view's place and cancels otherwise.
    #[test]
    fn mass_haul_dialog_lines() {
        let mut d = vol_dialog();
        d.command = "RD_MASSHAUL";
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.title, "Mass Haul");
        let ids: Vec<&str> = crate::commands::dialogs_hunt::controls(&def).into_iter().filter_map(|c| match c { DialogControl::Text { id, .. } => Some(id.as_str()), _ => None }).collect();
        assert_eq!(ids, MASS_KEYS);
        let submit = |d: &mut VolumesDialog, name: &str, swell: &str, shrink: &str, free: &str| {
            let ch = |index| DialogValue::Choice { index, text: String::new() };
            let t = |s: &str| DialogValue::Text(s.into());
            let v = std::collections::HashMap::from([
                ("alignment".to_string(), ch(0)),
                ("group".to_string(), ch(0)),
                ("corridor".to_string(), ch(0)),
                ("surf".to_string(), ch(1)),
                ("NAME".to_string(), t(name)),
                ("SWELL".to_string(), t(swell)),
                ("SHRINK".to_string(), t(shrink)),
                ("FREEHAUL".to_string(), t(free)),
            ]);
            d.on_dialog_response(DialogResponse::Submitted(v))
        };
        assert!(matches!(submit(&mut d, "MH 1", "0", "1", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("SWELL=0"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "a bad factor reopens the dialog");
        assert!(matches!(submit(&mut d, "MH 1", "1.2", "0.9", "150"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert_eq!(d.prompt(), "RD_MASSHAUL  Pick the lower-left corner of the mass haul view:");
        let line = dispatched(d.on_point([5.0, 6.0, 0.0]));
        assert_eq!(line, "RD_MASSHAUL GROUP=SL CORRIDOR=Main SURF=Existing_Ground NAME=MH_1 SWELL=1.2 SHRINK=0.9 FREEHAUL=150 Main Road AT=5:6");
        // A new name: Enter at the corner cancels.
        let mut d = vol_dialog();
        d.command = "RD_MASSHAUL";
        submit(&mut d, "", "1", "1", "");
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // A recorded name: Enter redraws it where it is.
        let mut d = vol_dialog();
        d.command = "RD_MASSHAUL";
        d.mass_views = vec!["MH 1".into()];
        submit(&mut d, "mh 1", "1", "1", "");
        assert!(d.prompt().contains("Enter to keep its place"), "{}", d.prompt());
        assert_eq!(dispatched(d.on_enter()), "RD_MASSHAUL GROUP=SL CORRIDOR=Main SURF=Existing_Ground NAME=mh_1 SWELL=1 SHRINK=1 Main Road");
    }

    /// The same fields as RD_VOLUMES, titled for the table, with OK; the
    /// text says the corner comes next.
    #[test]
    fn volume_table_dialog_fill() {
        let d = table_dialog();
        assert_eq!((d.align, d.group, d.corridor, d.surf), (0, 0, 0, 1));
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.title, "Volume Table");
        assert!(info(&def).contains("Pick Corner places the table's upper-left corner"), "{}", info(&def));
        assert_eq!(d.prompt(), "RD_VOLUMETABLE  Volume table:");
        assert!(d.can_tabulate());
        // Nothing to tabulate: no surface, or no alignment with both.
        let none = |a: Vec<VolAlign>, s: Vec<String>| VolumesDialog::new(a, s).can_tabulate();
        assert!(!none(vec![VolAlign { name: "A".into(), groups: vec!["SL".into()], corridors: vec![("K".into(), None)] }], vec![]));
        assert!(!none(
            vec![VolAlign { name: "A".into(), groups: vec!["SL".into()], corridors: vec![] }, VolAlign { name: "B".into(), groups: vec![], corridors: vec![("K".into(), None)] }],
            vec!["EG".into()]
        ));
    }

    /// OK doesn't dispatch: it asks for the corner here, and the click
    /// dispatches one line with AT=, which the typed form reads back.
    #[test]
    fn volume_table_dialog_lines() {
        let mut d = table_dialog();
        assert!(matches!(vol_submit(&mut d, 0, 1, 0, 1), CommandStep::NeedPoint), "OK must not dispatch into the corner prompt");
        assert!(d.modal_dialog().is_none());
        assert_eq!(d.prompt(), "RD_VOLUMETABLE  Pick the upper-left corner of the table:");
        let line = dispatched(d.on_point([12.5, -40.0, 0.0]));
        assert_eq!(line, "RD_VOLUMETABLE GROUP=Every_10 CORRIDOR=Main SURF=Existing_Ground Main Road AT=12.5:-40");
        let read = earthwork_args(line.strip_prefix("RD_VOLUMETABLE").unwrap()).unwrap();
        assert_eq!(
            read,
            VolArgs { alignment: "Main Road".into(), hex: None, group: Some("Every_10".into()), corridor: Some("Main".into()), surf: Some("Existing_Ground".into()), at: Some("12.5:-40".into()) }
        );
        assert!(earthwork_args("Main GROUP=SL STEP=2").unwrap_err().contains("Unknown option 'STEP'"));
        // Enter at the corner cancels; after it, Enter ends.
        let mut d = table_dialog();
        vol_submit(&mut d, 0, 0, 0, 1);
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint));
        // RD_VOLUMES still dispatches on OK.
        let mut d = vol_dialog();
        assert_eq!(dispatched(vol_submit(&mut d, 0, 0, 0, 1)), "RD_VOLUMES GROUP=SL CORRIDOR=Main SURF=Existing_Ground Main Road");

        // On a real project: the dispatched line draws as typed.
        let (p, a) = vol_project("voltable");
        let mut d = VolumesDialog::from_project(&p, "RD_VOLUMETABLE").unwrap();
        let mi = d.aligns.iter().position(|x| x.name == "Main Road").unwrap();
        let si = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        vol_submit(&mut d, mi, 0, 0, si);
        assert!(matches!(vol_submit(&mut d, mi, 0, 0, si), CommandStep::NeedPoint));
        assert!(d.error.is_none(), "{:?}", d.error);
        let line = dispatched(d.on_point([1.0, 2.0, 0.0]));
        assert_eq!(line, "RD_VOLUMETABLE GROUP=SL_1 CORRIDOR=Main_Road SURF=old_ground Main Road AT=1:2");
        let (mut o, _, rest) = split_args(line.strip_prefix("RD_VOLUMETABLE ").unwrap());
        let at = o.iter().position(|(k, _)| k == "AT").map(|i| o.remove(i).1);
        let run = volume_calc(&p, &a, rest, o, at).unwrap();
        assert_eq!((run.corridor.as_str(), run.surface.as_str(), run.at.as_deref()), ("Main_Road", "old_ground", Some("1:2")));
    }

    /// The volume table's text height is the run's alignment's own label set.
    #[test]
    fn volume_table_text_uses_the_alignments_set() {
        let (p, a) = vol_project("voltabheight");
        let run = volume_calc(&p, &a, "Main Road".into(), opts("GROUP=SL_1 CORRIDOR=Main_Road SURF=old_ground"), None).unwrap();
        let heights = |p: &Project| -> Vec<f64> {
            volume_table_entities(p, &run, [0.0, 0.0])
                .iter()
                .filter_map(|e| if let ocs_plugin_api::host::EntityType::Text(t) = e { Some(t.height) } else { None })
                .collect()
        };
        let before = heights(&p);
        assert!(!before.is_empty() && !before.contains(&4.25));
        p.save_label_overrides("Main Road", &crate::draw::LabelOverrides { text_height: Some(4.25), ..Default::default() }).unwrap();
        let after = heights(&p);
        assert!(after.contains(&4.25), "{after:?}");
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A name the line can't carry, or the typed form's refusal (a bad
    /// pairing), reopens with the message and the choices kept.
    #[test]
    fn volume_table_dialog_refusals() {
        let al = |n: &str, g: &[&str], c: &[&str]| VolAlign { name: n.into(), groups: g.iter().map(|s| s.to_string()).collect(), corridors: c.iter().map(|s| (s.to_string(), None)).collect() };
        for (aligns, surfaces, (g, c, s), want) in [
            (vec![al("Main  Road", &["SL"], &["K"])], vec!["EG"], (0, 0, 0), "can't carry this alignment's name"),
            (vec![al("A=B", &["SL"], &["K"])], vec!["EG"], (0, 0, 0), "can't carry this alignment's name"),
            (vec![al("#A", &["SL"], &["K"])], vec!["EG"], (0, 0, 0), "can't carry this alignment's name"),
            (vec![al("A", &["SL_1", "SL 1"], &["K"])], vec!["EG"], (1, 0, 0), "sample line group 'SL 1': the typed line can't carry"),
            (vec![al("A", &["SL"], &["Main_Road", "Main Road"])], vec!["EG"], (0, 1, 0), "corridor 'Main Road': the typed line can't carry"),
            (vec![al("A", &["SL"], &["K"])], vec!["old_ground", "old ground"], (0, 0, 1), "surface 'old ground': the typed line can't carry"),
            (vec![al("A", &[], &["K"])], vec!["EG"], (0, 0, 0), "Create a sample line group for 'A' first: "),
            (vec![al("A", &["SL"], &[])], vec!["EG"], (0, 0, 0), "Create a corridor for 'A' first: "),
        ] {
            let mut d = VolumesDialog::new(aligns, surfaces.iter().map(|s| s.to_string()).collect());
            d.command = "RD_VOLUMETABLE";
            assert!(matches!(vol_submit(&mut d, 0, g, c, s), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(want), "{want}: {:?}", d.error);
            assert!(d.prompt().contains(want), "{}", d.prompt());
            assert!(d.modal_dialog().is_some() && d.corner.is_none(), "reopens, no corner prompt");
            assert_eq!((d.group, d.corridor, d.surf), (g, c, s), "choices kept");
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // The calculation's own refusal, on a real project: a group that is
        // gone from the project by OK (as if deleted while the dialog was open).
        let (p, _) = vol_project("voltablebad");
        let mut d = VolumesDialog::from_project(&p, "RD_VOLUMETABLE").unwrap();
        d.aligns[0].groups.push("Gone".into());
        let bi = d.aligns.iter().position(|x| x.name == "B").unwrap();
        let si = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        assert_eq!(bi, 0);
        assert!(matches!(vol_submit(&mut d, 0, 1, 0, si), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no sample line group 'Gone'"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn volume_table_dialog_cancel() {
        let mut d = table_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(matches!(d.on_point([1.0, 1.0, 0.0]), CommandStep::NeedPoint));
    }

    fn surfvol_submit(d: &mut SurfVolumeDialog, base: usize, comp: usize, grid: &str, boundary: bool, cut: &str, fill: &str) -> CommandStep {
        let ch = |index| DialogValue::Choice { index, text: String::new() };
        let v = std::collections::HashMap::from([
            ("base".to_string(), ch(base)),
            ("comp".to_string(), ch(comp)),
            ("grid".to_string(), DialogValue::Text(grid.into())),
            ("boundary".to_string(), DialogValue::Bool(boundary)),
            ("cut".to_string(), DialogValue::Text(cut.into())),
            ("fill".to_string(), DialogValue::Text(fill.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn surfvol_line(d: &mut SurfVolumeDialog, base: usize, comp: usize, grid: &str, boundary: bool, cut: &str, fill: &str) -> String {
        dispatched(surfvol_submit(d, base, comp, grid, boundary, cut, fill))
    }

    /// OK with a boundary must not dispatch: a Dispatch may not lead into the
    /// pick, or the host's Enter would cancel it. It opens the pick, takes the
    /// polyline and dispatches the typed pick's form once.
    fn surfvol_pick(d: &mut SurfVolumeDialog, base: usize, comp: usize, grid: &str, cut: &str, fill: &str, handle: u64) -> String {
        let step = surfvol_submit(d, base, comp, grid, true, cut, fill);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.needs_object_pick(), "the pick follows OK");
        match d.on_object_pick(Handle::from(handle), [0.0; 3]) {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    /// The surfaces and the values a [`SurfVolumeDialog`] shows: the base
    /// and comparison options with their chosen indexes, the grid text, the
    /// boundary tick and the CUT and FILL texts.
    fn surfvol_shown(d: &SurfVolumeDialog) -> (Vec<String>, usize, usize, String, bool, String, String) {
        let def = d.modal_dialog().expect("open");
        let get = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).unwrap_or_else(|| panic!("no {id}"));
        let choice = |id: &str| match get(id) {
            DialogControl::Choice { options, default_index, .. } => (options.clone(), *default_index),
            other => panic!("not a choice: {other:?}"),
        };
        let text = |id: &str| match get(id) {
            DialogControl::Text { default, .. } => default.clone(),
            other => panic!("not a text: {other:?}"),
        };
        let (options, bi) = choice("base");
        let (_, ci) = choice("comp");
        let boundary = match get("boundary") {
            DialogControl::Checkbox { default, .. } => *default,
            other => panic!("not a checkbox: {other:?}"),
        };
        (options, bi, ci, text("grid"), boundary, text("cut"), text("fill"))
    }

    /// RD_SURFVOLUME's dialog: the surfaces (the first two chosen), no grid
    /// or boundary, factors 1.
    #[test]
    fn surf_volume_dialog_fill() {
        let d = SurfVolumeDialog::new(vec!["EG".into(), "Finished Grade".into(), "Main Road".into()]);
        let (names, bi, ci, grid, boundary, cut, fill) = surfvol_shown(&d);
        assert_eq!(names, ["EG", "Finished Grade", "Main Road"]);
        assert_eq!((bi, ci), (0, 1));
        assert_eq!((grid.as_str(), boundary, cut.as_str(), fill.as_str()), ("", false, "1", "1"));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Surface to Surface Volume", "Compute"));
        let info = info(&def);
        assert!(info.contains("sampled on a grid") && info.contains("factors multiply"), "{info}");
    }

    /// OK dispatches the typed form for the surfaces and options shown, except
    /// with a boundary: then it keeps the line, takes the polyline pick and
    /// dispatches the typed pick's form (`#<handle>`) once. The typed parser
    /// reads back exactly those, and the dialog is gone afterwards.
    #[test]
    fn surf_volume_dialog_ok() {
        let names = vec!["EG".to_string(), "Finished Grade".to_string()];
        // Defaults: exact, no boundary, factors 1.
        let mut d = SurfVolumeDialog::new(names.clone());
        let line = surfvol_line(&mut d, 0, 1, "", false, "1", "1");
        assert_eq!(line, "RD_SURFVOLUME EG Finished_Grade CUT=1 FILL=1");
        let a = volume_args(line.strip_prefix("RD_SURFVOLUME ").unwrap()).unwrap();
        assert_eq!(
            (a.base.as_str(), a.comp.as_str(), a.grid, a.boundary, a.pick, a.cut, a.fill),
            ("EG", "Finished_Grade", None, None, false, 1.0, 1.0)
        );
        assert!(d.modal_dialog().is_none());
        assert!(!d.needs_object_pick());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Every option, trimmed: a grid volume, a boundary pick and factors.
        // The polyline comes from the dialog's own pick, then one dispatch.
        let mut d = SurfVolumeDialog::new(names.clone());
        let line = surfvol_pick(&mut d, 1, 0, " 2.5 ", " 0.9 ", " 1.2 ", 0x1A);
        assert_eq!(line, "RD_SURFVOLUME Finished_Grade EG GRID=2.5 CUT=0.9 FILL=1.2 #1A");
        let a = volume_args(line.strip_prefix("RD_SURFVOLUME ").unwrap()).unwrap();
        assert_eq!((a.base.as_str(), a.comp.as_str(), a.grid, a.boundary.as_deref(), a.pick), ("Finished_Grade", "EG", Some(2.5), Some("1A"), false));
        assert_eq!((a.cut, a.fill), (0.9, 1.2));
        assert!(d.modal_dialog().is_none());
        assert!(!d.needs_object_pick());

        // Enter with no polyline picked cancels, as the typed PickObject does.
        let mut d = SurfVolumeDialog::new(names);
        assert!(matches!(surfvol_submit(&mut d, 0, 1, "", true, "1", "1"), CommandStep::NeedPoint));
        assert!(d.needs_object_pick());
        assert!(matches!(d.on_enter(), CommandStep::Cancel));

        // The typed form's BOUNDARY=PICK still asks for its own pick, whose
        // re-run arrives as a bare #handle with the options kept.
        let a = volume_args("EG Finished_Grade GRID=2 BOUNDARY=PICK CUT=0.9 FILL=1.2").unwrap();
        assert_eq!((a.boundary, a.pick, a.grid, a.cut), (None, true, Some(2.0), 0.9));
        let a = volume_args("EG Finished_Grade GRID=2 CUT=0.9 FILL=1.2 #1A").unwrap();
        assert_eq!((a.boundary.as_deref(), a.pick, a.grid, a.cut), (Some("1A"), false, Some(2.0), 0.9));
    }

    /// The dispatched line names the chosen surfaces exactly when their
    /// names have spaces (words joined with `_`); a name the typed line
    /// cannot carry is refused clearly, with the values kept.
    #[test]
    fn surf_volume_dialog_names() {
        let p = crate::project::tests::temp_project("surfvolnames");
        for n in ["Old Ground", "old_ground", "Main Road"] {
            p.save_surface(&vol_surface(n)).unwrap();
        }
        let mut d = SurfVolumeDialog::from_project(&p).expect("surfaces");
        let oi = d.surfaces.iter().position(|s| s == "Old Ground").unwrap();
        let mi = d.surfaces.iter().position(|s| s == "Main Road").unwrap();
        let ui = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let line = surfvol_line(&mut d, oi, mi, "", false, "1", "1");
        assert_eq!(line, "RD_SURFVOLUME Old_Ground Main_Road CUT=1 FILL=1");
        let a = volume_args(line.strip_prefix("RD_SURFVOLUME ").unwrap()).unwrap();
        // The parser keeps the typed tokens; the command resolves them.
        assert_eq!((a.base.as_str(), a.comp.as_str()), ("Old_Ground", "Main_Road"));
        assert_eq!((p.surface(&a.base).unwrap().name.as_str(), p.surface(&a.comp).unwrap().name.as_str()), ("Old Ground", "Main Road"));

        // The pick's dispatch keeps the same tokens, with the bare #handle.
        let mut d = SurfVolumeDialog::from_project(&p).unwrap();
        let line = surfvol_pick(&mut d, oi, mi, "", "1", "1", 0x2B);
        assert_eq!(line, "RD_SURFVOLUME Old_Ground Main_Road CUT=1 FILL=1 #2B");
        let a = volume_args(line.strip_prefix("RD_SURFVOLUME ").unwrap()).unwrap();
        assert_eq!((a.base.as_str(), a.comp.as_str(), a.boundary.as_deref()), ("Old_Ground", "Main_Road", Some("2B")));

        // A literal _ would be read as a space: refused, the values kept.
        let mut d = SurfVolumeDialog::from_project(&p).unwrap();
        assert!(matches!(surfvol_submit(&mut d, ui, mi, "", false, "1", "1"), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("can't carry") && e.contains("old_ground"), "{e}");
        assert_eq!((d.base, d.comp), (ui, mi));
        let (names, bi, ci, ..) = surfvol_shown(&d);
        assert_eq!((names.len(), bi, ci), (3, ui, mi));
        // =, # and odd whitespace are refused the same way.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfVolumeDialog::new(vec![name.into(), "Other".into()]);
            assert!(matches!(surfvol_submit(&mut d, 0, 1, "", false, "1", "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; fewer than two surfaces opens nothing;
    /// Cancel changes nothing.
    #[test]
    fn surf_volume_dialog_bad_and_cancel() {
        // The same surface twice.
        let mut d = SurfVolumeDialog::new(vec!["EG".into(), "Finished Grade".into()]);
        assert!(matches!(surfvol_submit(&mut d, 1, 1, "", false, "1", "1"), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("same surface"), "{e}");
        assert_eq!((d.base, d.comp), (1, 1));
        assert!(d.prompt().contains("Fix the values"));
        let def = d.modal_dialog().expect("reopened");
        assert!(info(&def).starts_with("Not computed: "));
        let (_, bi, ci, ..) = surfvol_shown(&d);
        assert_eq!((bi, ci), (1, 1));

        // Bad numbers: the typed form's own message, values kept.
        for (grid, cut, fill, want) in [
            ("0", "1", "1", "Grid spacing '0': needs a positive number"),
            ("-2", "1", "1", "Grid spacing '-2': needs a positive number"),
            ("2 5", "1", "1", "Grid spacing '2 5': needs a positive number"),
            ("", "-1", "1", "Cut factor '-1': needs a factor of 0 or more"),
            ("", "x", "1", "Cut factor 'x': needs a factor of 0 or more"),
            ("", "1", "inf", "Fill factor 'inf': needs a factor of 0 or more"),
        ] {
            let mut d = SurfVolumeDialog::new(vec!["EG".into(), "Finished Grade".into()]);
            assert!(matches!(surfvol_submit(&mut d, 0, 1, grid, false, cut, fill), CommandStep::NeedPoint), "{grid:?} {cut:?} {fill:?}");
            assert_eq!(d.error.as_deref(), Some(want));
            let (_, _, _, g, _, c, f) = surfvol_shown(&d);
            assert_eq!((g.as_str(), c.as_str(), f.as_str()), (grid, cut, fill), "{grid:?} {cut:?} {fill:?}");
        }
        // Fixed, it goes on.
        let mut d = SurfVolumeDialog::new(vec!["EG".into(), "Finished Grade".into()]);
        surfvol_submit(&mut d, 1, 1, "x", false, "1", "1");
        assert_eq!(surfvol_line(&mut d, 0, 1, "0.5", false, "1", "1"), "RD_SURFVOLUME EG Finished_Grade GRID=0.5 CUT=1 FILL=1");

        // Fewer than two surfaces: no dialog.
        let p = crate::project::tests::temp_project("surfvolfew");
        assert!(SurfVolumeDialog::from_project(&p).is_none());
        p.save_surface(&vol_surface("Only")).unwrap();
        assert!(SurfVolumeDialog::from_project(&p).is_none());

        // Cancel: nothing dispatched.
        p.save_surface(&vol_surface("Second")).unwrap();
        let mut d = SurfVolumeDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// RD_QUANTITIES' CORRIDOR= had the volume dialog's `_` bug (it read
    /// `Main_Road` as `Main Road` and found nothing). Looked up with
    /// find_named now: the listed `Main_Road` resolves from `Main_Road`,
    /// the exact spelling counts before a spaced `Main Road` on the same
    /// alignment, and with no CORRIDOR= the only one is still taken.
    #[test]
    fn quantities_corridor_underscore_name() {
        let (p, _) = vol_project("quantunderscore");
        // No CORRIDOR=: still the alignment's only corridor.
        assert_eq!(pick_corridor(&p, "Main Road", None).unwrap().name, "Main_Road");
        assert_eq!(pick_corridor(&p, "B", None).unwrap().name, "B_Road");
        // A spaced name beside the listed one, as a trap: exact counts first.
        let mut spaced = p.corridors().into_iter().find(|c| c.name == "Main_Road").unwrap();
        spaced.name = "Main Road".into();
        p.save_corridor(&spaced).unwrap();
        assert_eq!(pick_corridor(&p, "Main Road", Some("Main_Road".into())).unwrap().name, "Main_Road");
        assert_eq!(pick_corridor(&p, "Main Road", Some("Main Road".into())).unwrap().name, "Main Road");
        assert_eq!(pick_corridor(&p, "Main Road", Some("main_road".into())).unwrap().name, "Main_Road", "case ignored, exact first");
        assert_eq!(pick_corridor(&p, "Main Road", None).unwrap_err(), "Several corridors on this alignment; name one with CORRIDOR=");
        assert_eq!(pick_corridor(&p, "Main Road", Some("B_Road".into())).unwrap_err(), "'Main Road' has no corridor 'B Road'");
    }

    fn listed_on(list: &[(&str, &str)]) -> Vec<ListedOn> {
        list.iter().map(|&(a, n)| ListedOn { alignment: a.into(), name: n.into() }).collect()
    }

    /// SL_1 and SL_2 on Main Road, SL_3 on B; K1 on Main Road, K2 on B.
    fn quantities_dialog() -> QuantitiesDialog {
        QuantitiesDialog::new(
            vec!["Main Road".into(), "B".into()],
            listed_on(&[("Main Road", "SL_1"), ("Main Road", "SL_2"), ("B", "SL_3")]),
            listed_on(&[("Main Road", "K1"), ("B", "K2")]),
        )
    }

    fn quantities_submit(d: &mut QuantitiesDialog, alignment: usize, group: usize, corridor: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: alignment, text: String::new() }),
            ("group".to_string(), DialogValue::Choice { index: group, text: String::new() }),
            ("corridor".to_string(), DialogValue::Choice { index: corridor, text: String::new() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn quantities_line(d: &mut QuantitiesDialog, alignment: usize, group: usize, corridor: usize) -> String {
        match quantities_submit(d, alignment, group, corridor) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// Every alignment and every alignment's groups and corridors (each
    /// labelled with its own), the first pair with both picked, and the
    /// report file shown; a project with only one such pair opens on it.
    #[test]
    fn quantities_dialog_fill() {
        let d = quantities_dialog();
        assert_eq!((d.alignment, d.group, d.corridor), (0, 0, 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Material Quantities", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |id: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id: i, options, default_index, .. } if i == id => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        assert_eq!(choice("alignment"), Some((vec!["Main Road".to_string(), "B".into()], 0)));
        assert_eq!(choice("group"), Some((vec!["SL_1 (on Main Road)".to_string(), "SL_2 (on Main Road)".into(), "SL_3 (on B)".into()], 0)));
        assert_eq!(choice("corridor"), Some((vec!["K1 (on Main Road)".to_string(), "K2 (on B)".into()], 0)));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "Report file: reports/K1_SL_1_Quantities.csv")));
        assert!(d.prompt().contains("Material quantities"));

        // No named alignments: no dialog.
        let p = crate::project::tests::temp_project("quantitiesfill");
        assert!(QuantitiesDialog::from_project(&p).is_none());
        p.save_alignment(&AlignmentData::default()).unwrap();
        assert!(QuantitiesDialog::from_project(&p).is_none(), "an unnamed alignment");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp_2"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        // Only Ramp_2 has both a sample line group and a corridor.
        p.save_sample_group(&SampleLines::new("SL", "Ramp_2")).unwrap();
        let corridor = civil_engine::corridor::CorridorData {
            name: "K".into(),
            alignment: "Ramp_2".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        p.save_corridor(&corridor).unwrap();
        let d = QuantitiesDialog::from_project(&p).unwrap();
        assert_eq!((d.alignment, d.group, d.corridor), (1, 0, 0), "the only pair with both");
        assert_eq!(d.aligns, ["Main St", "Ramp_2"]);
        assert_eq!(d.group_options(), ["SL (on Ramp_2)"]);
        assert_eq!(d.corridor_options(), ["K (on Ramp_2)"]);

        // Nothing yet: the dropdowns say so.
        let d = QuantitiesDialog::new(vec!["A".into()], vec![], vec![]);
        assert_eq!(d.group_options(), ["(no sample line groups)"]);
        assert_eq!(d.corridor_options(), ["(no corridors)"]);
        assert_eq!(d.report_file(), "Create a sample line group first: Road Design › Cross Sections › Sample Lines.");
        let d = QuantitiesDialog::new(vec!["A".into()], listed_on(&[("A", "SL")]), vec![]);
        assert_eq!(d.report_file(), "Create a corridor first: Road Design › Corridors › Create Corridor.");
    }

    /// OK dispatches the typed form for the values shown, with spaces in a
    /// name as `_` and a real `_` kept; the typed parser reads it back.
    #[test]
    fn quantities_dialog_lines() {
        let mut d = quantities_dialog();
        let l = quantities_line(&mut d, 0, 0, 0);
        assert_eq!(l, "RD_QUANTITIES Main Road GROUP=SL_1 CORRIDOR=K1");
        assert_eq!(
            quantities_args(l.strip_prefix("RD_QUANTITIES ").unwrap()).unwrap(),
            QuantitiesArgs { alignment: "Main Road".into(), hex: None, group: Some("SL_1".into()), corridor: Some("K1".into()) }
        );
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = quantities_dialog();
        assert_eq!(quantities_line(&mut d, 1, 2, 1), "RD_QUANTITIES B GROUP=SL_3 CORRIDOR=K2");
        let mut d = QuantitiesDialog::new(
            vec!["Main Road".into()],
            listed_on(&[("Main Road", "Every 10")]),
            listed_on(&[("Main Road", "Main_Road")]),
        );
        assert_eq!(quantities_line(&mut d, 0, 0, 0), "RD_QUANTITIES Main Road GROUP=Every_10 CORRIDOR=Main_Road");
        // The typed form is unchanged: a handle, words, option case and order.
        assert_eq!(
            quantities_args("Main Road GROUP=Every_10 CORRIDOR=Main_Road").unwrap(),
            QuantitiesArgs { alignment: "Main Road".into(), hex: None, group: Some("Every_10".into()), corridor: Some("Main_Road".into()) }
        );
        assert_eq!(quantities_args("#1F corridor=K1").unwrap().hex.as_deref(), Some("1F"));
        assert_eq!(quantities_args("Main Road STEP=5").unwrap_err(), "Unknown option 'STEP' (GROUP, CORRIDOR)");
        assert_eq!(quantities_args("Main Road GROUP=A GROUP=B").unwrap_err(), "Unknown option 'GROUP' (GROUP, CORRIDOR)");
        assert_eq!(quantities_args("Main Road CORRIDOR=A CORRIDOR=B").unwrap_err(), "Unknown option 'CORRIDOR' (GROUP, CORRIDOR)");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn quantities_dialog_refusals_and_cancel() {
        // A group or corridor on another alignment: the typed lookup would miss.
        let mut d = quantities_dialog();
        assert!(matches!(quantities_submit(&mut d, 0, 2, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("'Main Road' has no sample line group 'SL 3'"));
        assert_eq!((d.alignment, d.group, d.corridor), (0, 2, 0), "kept");
        let def = d.modal_dialog().unwrap();
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("on another alignment"))));
        assert!(d.prompt().contains("Fix the values"));
        let kept = |id: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(*default_index),
                _ => None,
            })
        };
        assert_eq!((kept("alignment"), kept("group"), kept("corridor")), (Some(0), Some(2), Some(0)));

        let mut d = quantities_dialog();
        assert!(matches!(quantities_submit(&mut d, 0, 0, 1), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("'Main Road' has no corridor 'K2'"));
        assert_eq!((d.alignment, d.group, d.corridor), (0, 0, 1), "kept");

        // An alignment with no sample lines.
        let mut d = QuantitiesDialog::new(vec!["A".into(), "B".into()], listed_on(&[("B", "SL")]), listed_on(&[("A", "K"), ("B", "K")]));
        assert_eq!((d.alignment, d.group, d.corridor), (1, 0, 1), "opens on the pair with both");
        assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Create a sample line group for 'A' first: Road Design › Cross Sections › Sample Lines."));
        assert_eq!(d.alignment, 0, "kept");

        // An alignment with no corridor.
        let mut d = QuantitiesDialog::new(vec!["A".into()], listed_on(&[("A", "SL")]), vec![]);
        assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Create a corridor for 'A' first: Road Design › Corridors › Create Corridor."));

        // Names the typed line can't carry.
        for name in ["A=B", "#A", "Main #1", "A  B", " A"] {
            let mut d = QuantitiesDialog::new(vec![name.into()], listed_on(&[(name, "SL")]), listed_on(&[(name, "K")]));
            assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{name:?}: {:?}", d.error);
        }
        for name in ["A=B", "#A", "Group #1", "A  B", " A"] {
            let mut d = QuantitiesDialog::new(vec!["Main".into()], listed_on(&[("Main", name)]), listed_on(&[("Main", "K")]));
            assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this group's name"), "{name:?}: {:?}", d.error);
        }
        for name in ["A=B", "#A", "Road #1", "A  B", " A"] {
            let mut d = QuantitiesDialog::new(vec!["Main".into()], listed_on(&[("Main", "SL")]), listed_on(&[("Main", name)]));
            assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this corridor's name"), "{name:?}: {:?}", d.error);
        }
        // With Old Ground beside Old_Ground, the underscore one reads itself;
        // the spaced one's token would find it, so it is refused.
        let both = listed_on(&[("Main", "Old Ground"), ("Main", "Old_Ground")]);
        let mut d = QuantitiesDialog::new(vec!["Main".into()], both.clone(), listed_on(&[("Main", "K")]));
        assert_eq!(quantities_line(&mut d, 0, 1, 0), "RD_QUANTITIES Main GROUP=Old_Ground CORRIDOR=K");
        let mut d = QuantitiesDialog::new(vec!["Main".into()], both, listed_on(&[("Main", "K")]));
        assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another sample line group"), "{:?}", d.error);
        // The same for corridors.
        let both = listed_on(&[("Main", "Main Road"), ("Main", "Main_Road")]);
        let mut d = QuantitiesDialog::new(vec!["Main".into()], listed_on(&[("Main", "SL")]), both.clone());
        assert_eq!(quantities_line(&mut d, 0, 0, 1), "RD_QUANTITIES Main GROUP=SL CORRIDOR=Main_Road");
        let mut d = QuantitiesDialog::new(vec!["Main".into()], listed_on(&[("Main", "SL")]), both);
        assert!(matches!(quantities_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another corridor"), "{:?}", d.error);

        // Cancel changes nothing.
        let mut d = quantities_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// OK runs the typed calculation on a real project, so its own refusals
    /// (a missing assembly, fewer than two lines on the profile) reopen with
    /// the message and the choices kept; a good pair dispatches without
    /// writing the report first.
    #[test]
    fn quantities_dialog_project_check() {
        use civil_engine::corridor::CorridorData;
        let (p, _) = vol_project("quantitiesproject");
        // The lane copy has no shapes by default; give it a pavement so
        // quantities exist.
        crate::project::tests::save_road_copy(&p, "Road", 0.2);
        let indices = |d: &QuantitiesDialog| {
            let a = d.aligns.iter().position(|a| a == "Main Road").unwrap();
            let g = d.groups.iter().position(|g| g.alignment == "Main Road" && g.name == "SL_1").unwrap();
            let c = d.corridors.iter().position(|c| c.alignment == "Main Road" && c.name == "Main_Road").unwrap();
            (a, g, c)
        };
        let mut d = QuantitiesDialog::from_project(&p).unwrap();
        let (ai, gi, ci) = indices(&d);
        assert_eq!(quantities_line(&mut d, ai, gi, ci), "RD_QUANTITIES Main Road GROUP=SL_1 CORRIDOR=Main_Road");
        assert!(!p.dir.join("reports").exists(), "OK wrote the report before dispatch");

        // The corridor covers only one sample line.
        let narrow = CorridorData { end: Some(5.0), ..p.corridors().into_iter().find(|c| c.name == "Main_Road").unwrap() };
        p.save_corridor(&narrow).unwrap();
        let mut d = QuantitiesDialog::from_project(&p).unwrap();
        let (ai, gi, ci) = indices(&d);
        assert!(matches!(quantities_submit(&mut d, ai, gi, ci), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Fewer than two sample lines lie on the corridor's profile."));
        assert_eq!((d.alignment, d.group, d.corridor), (ai, gi, ci), "kept");
        assert!(d.modal_dialog().is_some());

        // An assembly gone from the project (as if deleted while open).
        let mut c = p.corridors().into_iter().find(|c| c.name == "Main_Road").unwrap();
        c.assembly = "Gone".into();
        p.save_corridor(&c).unwrap();
        let mut d = QuantitiesDialog::from_project(&p).unwrap();
        let (ai, gi, ci) = indices(&d);
        assert!(matches!(quantities_submit(&mut d, ai, gi, ci), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("No assembly 'Gone' (save it from RD_COMPOSER)"));
        assert_eq!((d.alignment, d.group, d.corridor), (ai, gi, ci), "kept");
    }

    /// Bad typed arguments to the section commands: each is refused with a
    /// message, and no input panics the parser.
    #[test]
    fn bad_section_arguments_are_refused() {
        for a in ["EG", "EG FG GRID=0", "EG FG GRID=-1", "EG FG GRID=nan", "EG FG GRID=inf", "EG FG CUT=-1", "EG FG CUT=nan", "EG FG FILL=inf", "EG FG X=1"] {
            assert!(volume_args(a).is_err(), "volume_args({a:?})");
        }
        assert!(volume_args("EG FG GRID=10 CUT=1.2 FILL=0.9").is_ok());
        assert!(earthwork_args("X=1").is_err());
        assert!(earthwork_args("Main AT=1+000 GROUP=G").is_ok());
        assert!(quantities_args("X=1").is_err());
        assert!(quantities_args("Main GROUP=G").is_ok());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = volume_args(a);
            let _ = earthwork_args(a);
            let _ = quantities_args(a);
        }
    }
}
