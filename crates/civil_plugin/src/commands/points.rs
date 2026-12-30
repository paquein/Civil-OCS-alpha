//! COGO point commands.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_STAKEOUT <alignment> [GROUP=<group> | POINTS=<range>] [PROFILE=<profile>]`:
/// Civil 3D's stakeout report: each point's station and offset (right +)
/// from the alignment, and with PROFILE= the profile elevation there and
/// the cut/fill to the point (profile − point, positive = fill). Points not
/// beside the alignment are listed at the end. Writes
/// `reports/<alignment>_Stakeout.csv`. Bare, with a project open,
/// [`StakeoutDialog`] asks for the alignment, the points and the profile;
/// with no alignments it says so. Options without a name pick one.
pub fn stakeout(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match StakeoutDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let StakeoutArgs { opts, hex, name, group, range, profile: prof } = stakeout_args(args)?;
        let name = match (hex, name.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => name,
            (None, true) => {
                project::current(host)?;
                PickAlignment { command: "RD_STAKEOUT", args: opts_text(&opts) }.start(host);
                return Ok(());
            }
        };
        let p = project::current(host)?;
        run_stakeout(host, &p, &name, group, range, prof)
    });
}

/// The typed [`stakeout`] once its alignment is named, on `p`.
fn run_stakeout(host: &mut dyn HostApi, p: &Project, name: &str, group: Option<String>, range: Option<Vec<u32>>, prof: Option<String>) -> Result<(), String> {
    let a = Alignment::new(&p.alignment(name)?).map_err(|e| e.to_string())?;
    let aname = a.name.clone().unwrap_or_else(|| name.to_owned());
    let store = p.points()?;
    let pts = stakeout_points(&store, group.as_deref(), range.as_deref())?;
    let profile = match &prof {
        Some(n) => Some(find_profile(p, n, Some(&aname))?.profile().map_err(|e| e.to_string())?),
        None => None,
    };
    let stakes = crate::report::stakes(&a, pts.iter().copied());
    let off = stakes.iter().filter(|k| k.at.is_none()).count();
    let path = p.dir.join("reports").join(format!("{}_Stakeout.csv", project::file_stem(&aname)));
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let csv = crate::report::stakeout_report(&a, &stakes, profile.as_ref());
    civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    let html = crate::rptout::html_beside(&path, &csv, &format!("Stakeout Report — {aname}"), &p.name)?;
    host.push_output(&format!("  HTML: {}", html.display()));
    if off > 0 {
        host.push_output(&format!("  {} {} not beside '{aname}'; listed at the end.", plural(off, "point"), one_or(off, "is", "are")));
    }
    host.push_info(&format!("Civil-OCS: stakeout of {} from '{aname}' written to {}.", plural(stakes.len() - off, "point"), path.display()));
    Ok(())
}

/// `RD_STAKEOUT`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct StakeoutArgs {
    /// The options as given (a pick re-runs the command with them).
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    /// GROUP=, `_` read as a space.
    group: Option<String>,
    /// POINTS=, as point numbers.
    range: Option<Vec<u32>>,
    profile: Option<String>,
}

/// `args` as `RD_STAKEOUT` reads them. Shared with [`StakeoutDialog`], so
/// its line reads as the typed form does.
fn stakeout_args(args: &str) -> Result<StakeoutArgs, String> {
    let (opts, hex, name) = split_args(args);
    let mut out = StakeoutArgs { hex, name, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "GROUP" => out.group = Some(v.clone()),
            "POINTS" => out.range = Some(civil_engine::points::parse_range(v).map_err(|e| e.to_string())?),
            "PROFILE" => out.profile = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (GROUP, POINTS, PROFILE)")),
        }
    }
    if out.group.is_some() && out.range.is_some() {
        return Err("Give GROUP= or POINTS=, not both.".into());
    }
    out.opts = opts;
    Ok(out)
}

/// The points a `GROUP=`/`POINTS=` choice names: a group's, a range's or
/// all of them. Fails for an unknown group.
fn chosen_points<'a>(store: &'a civil_engine::points::PointStore, group: Option<&str>, range: Option<&[u32]>) -> Result<Vec<&'a civil_engine::points::CogoPoint>, String> {
    Ok(match (group, range) {
        (Some(g), _) => store.select(Some(g)).map_err(|e| e.to_string())?,
        (_, Some(r)) => store.points.iter().filter(|q| r.binary_search(&q.number).is_ok()).collect(),
        _ => store.points.iter().collect(),
    })
}

/// The points `RD_STAKEOUT` reports: a group's, a range's or all of them.
/// Fails for an unknown group or when there are none.
fn stakeout_points<'a>(store: &'a civil_engine::points::PointStore, group: Option<&str>, range: Option<&[u32]>) -> Result<Vec<&'a civil_engine::points::CogoPoint>, String> {
    let pts = chosen_points(store, group, range)?;
    if pts.is_empty() {
        return Err("No points to stake out.".into());
    }
    Ok(pts)
}

/// Which points the [`StakeoutDialog`] reports.
#[derive(Debug, Clone, Copy, PartialEq)]
enum StakeoutPoints {
    All,
    Group,
    Range,
}


/// The bare `RD_STAKEOUT` dialog: the alignment, the points (all, a group
/// or a range, with one value for the group or range) and an optional
/// profile. OK checks the values as the typed form would and dispatches
/// it; a refusal reopens the dialog with the message and the values as
/// given. Cancel changes nothing.
struct StakeoutDialog {
    /// The project's named alignments.
    aligns: Vec<String>,
    /// Every profile as (alignment, profile name), by alignment.
    profiles: Vec<(String, String)>,
    /// The project's points, to check groups and ranges.
    store: civil_engine::points::PointStore,
    /// `aligns[align]`.
    align: usize,
    points: StakeoutPoints,
    /// The group's name or the range.
    value: String,
    /// 0 is none, then `profiles[profile - 1]`.
    profile: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl StakeoutDialog {
    /// The points chosen, as the list shows them.
    fn which(&self) -> super::group_pick::Which {
        use super::group_pick::Which;
        match self.points {
            StakeoutPoints::All => Which::All,
            StakeoutPoints::Group => Which::Group(self.value.clone()),
            StakeoutPoints::Range => Which::Numbers,
        }
    }

    fn new(aligns: Vec<String>, profiles: Vec<(String, String)>, store: civil_engine::points::PointStore) -> Self {
        Self { aligns, profiles, store, align: 0, points: StakeoutPoints::All, value: String::new(), profile: 0, error: None, closed: false }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        if aligns.is_empty() {
            return Ok(None);
        }
        let profiles = aligns.iter().flat_map(|a| p.profiles(a).into_iter().map(move |f| (a.clone(), f.name))).collect();
        Ok(Some(Self::new(aligns, profiles, p.points()?)))
    }

    /// The profiles the list offers: the chosen alignment's, by their
    /// place in `profiles`.
    fn profile_rows(&self) -> Vec<usize> {
        let Some(a) = self.aligns.get(self.align) else { return Vec::new() };
        (0..self.profiles.len()).filter(|i| self.profiles[*i].0 == *a).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Stakeout Report").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        // Hunt 4 (F): the chosen alignment's profiles; the others' are not offered.
        let rows = self.profile_rows();
        let profiles = std::iter::once("None".to_owned()).chain(rows.iter().map(|i| self.profiles[*i].1.clone())).collect();
        d.with_control(DialogControl::InfoText {
            text: "Each point's station and offset (right +) from the alignment and, with a profile, the cut or fill to it there (+ is fill), written to reports/ in the project.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.aligns.clone(), default_index: self.align })
        .with_control(DialogControl::Choice {
            id: "points".into(),
            label: "Points:".into(),
            options: super::group_pick::which_options(&super::group_pick::names(&self.store), true),
            default_index: super::group_pick::which_index(&super::group_pick::names(&self.store), true, &self.which()),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Point numbers (10-20,25):".into(), default: if self.points == StakeoutPoints::Group { String::new() } else { self.value.clone() } })
        .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile (cut/fill):".into(), options: profiles, default_index: super::dialog_rules::narrowed_index(&rows, self.profile) })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GROUP", "Point group"), ("POINTS", "Point numbers"), ("PROFILE", "Profile")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // The profile list as shown: the rows of the alignment before this answer.
        let rows = self.profile_rows();
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            self.profile = super::dialog_rules::narrowed_read(&rows, *index);
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        // Another alignment chosen: a profile that is not one of its own
        // goes back to None.
        if !self.profile_rows().contains(&self.profile.wrapping_sub(1)) {
            self.profile = 0;
        }
        // One list says which points: all, a group by name, or the
        // numbers typed below it (U5).
        let typed = match values.get("value") {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        if let Some(DialogValue::Choice { index, .. }) = values.get("points") {
            use super::group_pick::Which;
            match super::group_pick::which_at(&super::group_pick::names(&self.store), true, *index) {
                Some(Which::All) => {
                    self.points = StakeoutPoints::All;
                    self.value = typed.unwrap_or_default();
                }
                Some(Which::Group(g)) => (self.points, self.value) = (StakeoutPoints::Group, g),
                Some(Which::Numbers) => (self.points, self.value) = (StakeoutPoints::Range, typed.unwrap_or_default()),
                None => {}
            }
        } else if let Some(t) = typed {
            self.value = t;
        }
        let name = self.aligns[self.align].as_str();
        // The line reads the name as words; = and # read as options and handles.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this alignment's name (spaces between words, no = or #)"));
        }
        let mut line = format!("RD_STAKEOUT {name}");
        let mut group = None;
        match self.points {
            StakeoutPoints::All => {}
            StakeoutPoints::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the point group's name.".into());
                }
                let Some(stored) = self.store.group(g) else {
                    return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                };
                // GROUP= is one word: spaces as `_`, a real `_` kept. The
                // stored group exists; the read-back below refuses a token
                // that would find another group.
                let Some(token) = carried_token(g) else {
                    return Err(format!("'{g}': the typed line can't carry this group's name in GROUP= (single spaces between words; no = or #)"));
                };
                line += &format!(" GROUP={token}");
                group = Some(stored.name.clone());
            }
            StakeoutPoints::Range => {
                // Spaces beside , and - are dropped; any others split the token.
                let r = self.value.split(',').map(|part| part.split('-').map(str::trim).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(",");
                if r.is_empty() {
                    return Err("Give the point numbers, such as 10-20,25.".into());
                }
                if r.contains(char::is_whitespace) {
                    return Err(format!("POINTS='{}': numbers need a comma or - between them", self.value));
                }
                line += &format!(" POINTS={r}");
            }
        }
        if self.profile > 0 {
            let (on, f) = &self.profiles[self.profile - 1];
            if on != name {
                return Err(format!("profile '{f}' is on '{on}', not on '{name}'"));
            }
            // One word: spaces as `_`, a real `_` kept; the find_named check
            // below refuses a token that would read another profile.
            let Some(token) = carried_token(f) else {
                return Err(format!("'{f}': the typed line can't carry this profile's name"));
            };
            // PROFILE= finds the name as find_named reads it: it must read
            // this profile and no other on the alignment.
            let mine: Vec<&str> = self.profiles.iter().filter(|(a, _)| a == name).map(|(_, n)| n.as_str()).collect();
            if find_named(&mine, &token).map(|i| mine[i]) != Some(f.as_str()) {
                return Err(format!("'{f}': the typed line can't carry this profile's name (it would read another profile)"));
            }
            line += &format!(" PROFILE={token}");
        }
        // The typed form's own checks, on the line OK would dispatch.
        let read = stakeout_args(line.strip_prefix("RD_STAKEOUT ").unwrap())?;
        if read.name != name || read.hex.is_some() {
            return Err(format!("the typed line would read the alignment as '{}'", read.name));
        }
        if read.group.as_deref().and_then(|g| self.store.group(g)).map(|g| &g.name) != group.as_ref() {
            return Err("the typed line would read another point group".into());
        }
        stakeout_points(&self.store, read.group.as_deref(), read.range.as_deref())?;
        Ok(line)
    }
}

impl InteractiveCommand for StakeoutDialog {
    /// Hunt 4 (F): the profile list follows the alignment chosen, in the
    /// open dialog: it holds that alignment's profiles.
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
            Some(e) => format!("RD_STAKEOUT  {e}. Fix the values:"),
            None => "RD_STAKEOUT  Stakeout report:".into(),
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

/// `RD_POINTTABLE`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct PointTableArgs {
    /// The options as given (a pick re-runs the command with them).
    opts: Vec<(String, String)>,
    /// GROUP=, `_` read as a space.
    group: Option<String>,
    /// POINTS=, as point numbers.
    range: Option<Vec<u32>>,
    /// AT= as (northing, easting).
    at: Option<[f64; 2]>,
}

/// `AT=` as (northing, easting): typed `<x>,<y>` (easting first, as every
/// typed `AT=`), or `<x>:<y>` for a corner picked through [`at_token`].
fn point_table_at(v: &str) -> Result<[f64; 2], String> {
    at_ne(v)
}

/// `args` as `RD_POINTTABLE` reads them. Shared with [`PointTableDialog`],
/// so its line reads as the typed form does.
fn point_table_args(args: &str) -> Result<PointTableArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_POINTTABLE takes no pick; give GROUP= or POINTS=".into());
    }
    if !rest.is_empty() {
        return Err(format!("'{rest}': give GROUP= or POINTS= for the points to tabulate"));
    }
    let mut out = PointTableArgs::default();
    for (k, v) in &opts {
        match k.as_str() {
            "GROUP" => out.group = Some(v.clone()),
            "POINTS" => out.range = Some(civil_engine::points::parse_range(v).map_err(|e| e.to_string())?),
            "AT" => out.at = Some(point_table_at(v)?),
            _ => return Err(format!("Unknown option '{k}' (GROUP, POINTS, AT)")),
        }
    }
    if out.group.is_some() && out.range.is_some() {
        return Err("Give GROUP= or POINTS=, not both.".into());
    }
    out.opts = opts;
    Ok(out)
}

/// `RD_POINTTABLE [GROUP=<g> | POINTS=<range>] [AT=<x>,<y>]`: draws a table
/// of COGO points (number, northing, easting, elevation, description) in
/// the drawing on `C-POINTS-TABL`, its upper-left corner at AT. With no
/// AT, pick the corner. The table doesn't follow later point edits; run it
/// again, which replaces the table drawn before, leaving no duplicates.
/// Bare, with a project open, [`PointTableDialog`] asks for the points and
/// the corner; with no points it says so.
pub fn point_table(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            let store = p.points()?;
            if store.points.is_empty() {
                return Err(format!("Project '{}' has no points. Import some with RD_POINTIMPORT.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(PointTableDialog::new(store))));
            return Ok(());
        }
        let a = point_table_args(args)?;
        let p = project::current(host)?;
        run_point_table(host, &p, a)
    });
}

/// [`point_table`]'s body with the project open: the chosen points, then
/// the table at AT or a corner pick.
fn run_point_table(host: &mut dyn HostApi, p: &Project, a: PointTableArgs) -> Result<(), String> {
    let store = p.points()?;
    let pts = chosen_points(&store, a.group.as_deref(), a.range.as_deref())?;
    if pts.is_empty() {
        return Err("No points to tabulate.".into());
    }
    let Some(at) = a.at else {
        host.start_interactive(crate::commands::polished(Box::new(PickPointTableCorner { args: opts_text(&a.opts) })));
        return Ok(());
    };
    host.push_undo(&undo_cmd("RD_POINTTABLE"));
    // AT is (northing, easting); the drawing is x = easting, y = northing.
    let n = draw_point_table(host, &pts, [at[1], at[0]], p.label_set().text_height);
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "Civil-OCS: point table with {} at N {:.3} E {:.3} ({n_entities}).",
        plural(pts.len(), "row"),
        at[0],
        at[1], n_entities = plural(n, "entity")
    ));
    Ok(())
}

/// Erase the point table drawn before and draw `points` in its place, with
/// its upper-left corner at `origin`. Call inside an undo group, then
/// `bump_geometry` and `set_dirty`.
pub(super) fn draw_point_table(host: &mut dyn HostApi, points: &[&civil_engine::points::CogoPoint], origin: [f64; 2], h: f64) -> usize {
    draw::ensure_layers(host);
    let tag = Tag::point_table();
    draw::erase_tagged(host, &[crate::ptable::LAYER_POINT_TABLE], &tag);
    draw::add_tagged(host, crate::ptable::table_entities(points, origin, h), &tag)
}

/// RD_POINTTABLE's corner pick: the next click dispatches the line with
/// AT=.
struct PickPointTableCorner {
    /// The options as typed.
    args: String,
}

impl InteractiveCommand for PickPointTableCorner {
    fn prompt(&self) -> String {
        "RD_POINTTABLE  Pick the upper-left corner of the table:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_POINTTABLE {} {}", at_token(pt), self.args).trim_end().to_owned())
    }
}

/// Which points the [`PointTableDialog`] tabulates.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PointTablePoints {
    All,
    Group,
    Range,
}


/// Where [`PointTableDialog`] is: showing the dialog, picking the corner
/// after an OK that left AT blank, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TableStage {
    Form,
    Pick,
    Done,
}

/// What OK does: dispatch the typed line now, or keep it for the corner
/// pick.
enum TableOk {
    Dispatch(String),
    Pick(String),
}

/// The bare `RD_POINTTABLE` dialog: the points (all, a group or a range,
/// with one value) and the corner's AT. OK checks the values as the typed
/// form would. With a blank AT it keeps the line and takes the corner here
/// (a Dispatch may not lead into a pick), then dispatches once with `AT=`;
/// Enter at the corner cancels, as at any point prompt. A refusal reopens
/// the dialog with the message and the values as given. Cancel changes
/// nothing.
struct PointTableDialog {
    /// The project's points, to check groups and ranges.
    store: civil_engine::points::PointStore,
    points: PointTablePoints,
    /// The group's name or the range.
    value: String,
    /// The AT field's text (`x,y`, easting first; blank: pick the corner).
    at: String,
    error: Option<String>,
    stage: TableStage,
    /// The typed line after OK, for the pick's dispatch.
    rest: String,
}

impl PointTableDialog {
    /// The points chosen, as the list shows them.
    fn which(&self) -> super::group_pick::Which {
        use super::group_pick::Which;
        match self.points {
            PointTablePoints::All => Which::All,
            PointTablePoints::Group => Which::Group(self.value.clone()),
            PointTablePoints::Range => Which::Numbers,
        }
    }

    fn new(store: civil_engine::points::PointStore) -> Self {
        Self { store, points: PointTablePoints::All, value: String::new(), at: String::new(), error: None, stage: TableStage::Form, rest: String::new() }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Point Table").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Draws the points' number, northing, easting, elevation and description as a table, replacing the one drawn before.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "points".into(),
            label: "Points:".into(),
            options: super::group_pick::which_options(&super::group_pick::names(&self.store), true),
            default_index: super::group_pick::which_index(&super::group_pick::names(&self.store), true, &self.which()),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Point numbers (10-20,25):".into(), default: if self.points == PointTablePoints::Group { String::new() } else { self.value.clone() } })
        .with_control(DialogControl::Text { id: "at".into(), label: "Upper-left corner (x,y: easting,northing; blank: pick):".into(), default: self.at.clone() })
        .submit_label("Draw")
    }

    /// Keep the submitted values, then what OK does with them, or why the
    /// typed form would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<TableOk, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GROUP", "Point group"), ("POINTS", "Point numbers"), ("AT", "Upper-left corner")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<TableOk, String> {
        // One list says which points: all, a group by name, or the
        // numbers typed below it (U5).
        let typed = match values.get("value") {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        if let Some(DialogValue::Choice { index, .. }) = values.get("points") {
            use super::group_pick::Which;
            match super::group_pick::which_at(&super::group_pick::names(&self.store), true, *index) {
                Some(Which::All) => {
                    self.points = PointTablePoints::All;
                    self.value = typed.unwrap_or_default();
                }
                Some(Which::Group(g)) => (self.points, self.value) = (PointTablePoints::Group, g),
                Some(Which::Numbers) => (self.points, self.value) = (PointTablePoints::Range, typed.unwrap_or_default()),
                None => {}
            }
        } else if let Some(t) = typed {
            self.value = t;
        }
        if let Some(DialogValue::Text(t)) = values.get("at") {
            self.at = t.trim().to_owned();
        }
        let mut line = "RD_POINTTABLE".to_string();
        let mut group = None;
        match self.points {
            PointTablePoints::All => {}
            PointTablePoints::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the point group's name.".into());
                }
                let Some(stored) = self.store.group(g) else {
                    return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                };
                let Some(token) = carried_token(g) else {
                    return Err(format!("'{g}': the typed line can't carry this group's name in GROUP= (single spaces between words; no = or #)"));
                };
                line += &format!(" GROUP={token}");
                group = Some(stored.name.clone());
            }
            PointTablePoints::Range => {
                // Spaces beside , and - are dropped; any others split the token.
                let r = self.value.split(',').map(|part| part.split('-').map(str::trim).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(",");
                if r.is_empty() {
                    return Err("Give the point numbers, such as 10-20,25.".into());
                }
                if r.contains(char::is_whitespace) {
                    return Err(format!("POINTS='{}': numbers need a comma or - between them", self.value));
                }
                line += &format!(" POINTS={r}");
            }
        }
        // The typed form's own checks, on the line OK would dispatch.
        let read = point_table_args(line.strip_prefix("RD_POINTTABLE ").unwrap_or(""))?;
        if read.group.as_deref().and_then(|g| self.store.group(g)).map(|g| &g.name) != group.as_ref() {
            return Err("The typed line would read another point group.".into());
        }
        let pts = chosen_points(&self.store, read.group.as_deref(), read.range.as_deref())?;
        if pts.is_empty() {
            return Err("No points to tabulate.".into());
        }
        if self.at.is_empty() {
            return Ok(TableOk::Pick(line));
        }
        // The field takes `x,y` (easting first), as the typed AT= does; a
        // picked corner's `:` token is not typed here.
        if self.at.contains(':') {
            return Err(format!("AT={}: bad point (give it as x,y)", self.at));
        }
        let [n, e] = at_ne(&self.at)?;
        let line = format!("{line} AT={e},{n}");
        let read = point_table_args(line.strip_prefix("RD_POINTTABLE ").unwrap())?;
        if read.at != Some([n, e]) {
            return Err(format!("AT={}: bad point (give it as x,y)", self.at));
        }
        Ok(TableOk::Dispatch(line))
    }
}

impl InteractiveCommand for PointTableDialog {
    fn prompt(&self) -> String {
        match self.stage {
            TableStage::Form => match &self.error {
                Some(e) => format!("RD_POINTTABLE  {e}. Fix the values:"),
                None => "RD_POINTTABLE  Point table:".into(),
            },
            TableStage::Pick => "RD_POINTTABLE  Pick the upper-left corner of the table:".into(),
            TableStage::Done => String::new(),
        }
    }
    /// After an OK that left AT blank, the next click dispatches the typed
    /// line once with `AT=`; otherwise clicks do nothing.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.stage {
            TableStage::Pick => {
                self.stage = TableStage::Done;
                CommandStep::Dispatch(format!("{} {}", self.rest, at_token(pt)))
            }
            _ => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the table's corner mark follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.stage != TableStage::Pick {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, true)
    }
    /// Enter keeps the dialog while it is open; after an OK that left AT
    /// blank it cancels the pick, as at any point prompt; it just ends after
    /// a dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            TableStage::Form => CommandStep::NeedPoint,
            TableStage::Pick => CommandStep::Cancel,
            TableStage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == TableStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = TableStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(TableOk::Pick(rest)) => {
                // Keep the line and take the corner here: a Dispatch may not
                // lead into start_interactive, or the host's Enter cancels it.
                self.rest = rest;
                self.error = None;
                self.stage = TableStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(TableOk::Dispatch(line)) => {
                self.stage = TableStage::Done;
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

/// `RD_POINTEXPORT`'s arguments as the typed form reads them.
#[derive(Debug, PartialEq)]
struct PointExportArgs {
    /// FORMAT= as given.
    format: String,
    /// The parsed [`civil_engine::points::PointFormat`].
    fmt: civil_engine::points::PointFormat,
    /// GROUP=, `_` read as a space.
    group: Option<String>,
    /// DESC=FULL (raw descriptions otherwise).
    full: bool,
    /// The file as given; empty is the default path.
    file: String,
}

impl Default for PointExportArgs {
    fn default() -> Self {
        let format = "PNEZD";
        Self {
            format: format.into(),
            fmt: civil_engine::points::PointFormat::parse(format).expect("PNEZD is a point format"),
            group: None,
            full: false,
            file: String::new(),
        }
    }
}

/// `args` as `RD_POINTEXPORT` reads them. Shared with [`PointExportDialog`],
/// so its line reads as the typed form does.
fn pointexport_args(args: &str) -> Result<PointExportArgs, String> {
    let (opts, _, file) = split_args(args);
    let mut out = PointExportArgs { file, ..Default::default() };
    for (k, v) in opts {
        match k.as_str() {
            "FORMAT" => out.format = v,
            "GROUP" => out.group = Some(v.clone()),
            "DESC" => {
                out.full = match v.to_ascii_uppercase().as_str() {
                    "RAW" => false,
                    "FULL" => true,
                    _ => return Err(format!("DESC={v}: RAW or FULL")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (FORMAT, GROUP, DESC)")),
        }
    }
    out.fmt = civil_engine::points::PointFormat::parse(&out.format).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The bare `RD_POINTEXPORT` dialog: the format, the points (all or a
/// group), raw or full descriptions, and the file (blank: the default path,
/// shown). OK checks the values as the typed form would and dispatches the
/// line once; a refusal reopens the dialog with the message and the values
/// as given. Cancel changes nothing.
struct PointExportDialog {
    /// The project's points, to list the groups and check that some export.
    store: civil_engine::points::PointStore,
    /// The project's folder, for the default path.
    dir: std::path::PathBuf,
    /// The project's name, for the default path.
    project: String,
    /// FORMAT=.
    format: String,
    /// 0 is all points, then `store.groups[group - 1]`.
    group: usize,
    /// DESC=FULL.
    full: bool,
    /// The file as typed; empty is the default path.
    file: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointExportDialog {
    fn new(dir: std::path::PathBuf, project: String, store: civil_engine::points::PointStore) -> Self {
        Self { store, dir, project, format: "PNEZD".into(), group: 0, full: false, file: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        if store.points.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self::new(p.dir.clone(), p.name.clone(), store)))
    }

    /// The chosen group's name, or `None` for all points.
    fn group_name(&self) -> Option<&str> {
        (self.group > 0).then(|| self.store.groups[self.group - 1].name.as_str())
    }

    /// Where a blank file goes for all points: `<project>/points/<project>.csv`.
    /// A group writes its own name beside it (see the note in `dialog`).
    fn default_path(&self) -> std::path::PathBuf {
        self.dir.join("points").join(format!("{}.csv", project::file_stem(&self.project)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Export Points").width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        // The built-in All Points group is the first choice already.
        let groups = std::iter::once("All points".to_owned()).chain(self.store.groups.iter().filter(|g| !g.is_all_points()).map(|g| g.name.clone())).collect();
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Writes the points as a comma-separated file with no header line. A blank file goes to points/{} in the project, or <group>.csv there for a group.",
                self.default_path().file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
            ),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "format".into(), label: "Columns, in order (P, N, E, Z, D):".into(), default: self.format.clone() })
        .with_control(DialogControl::Choice { id: "group".into(), label: "Points:".into(), options: groups, default_index: self.group })
        .with_control(DialogControl::Choice { id: "desc".into(), label: "Descriptions:".into(), options: vec!["Raw (as surveyed)".into(), "Full (from the description keys)".into()], default_index: if self.full { 1 } else { 0 } })
        .with_control(DialogControl::Text { id: "file".into(), label: "File (blank: as above):".into(), default: self.file.clone() })
        .submit_label("Export")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("FORMAT", "Columns"), ("GROUP", "Point group"), ("DESC", "Descriptions")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Text(t)) = values.get("format") {
            self.format = t.trim().to_owned();
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("group") {
            if *index <= self.store.groups.len() {
                self.group = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("desc") {
            self.full = *index == 1;
        }
        if let Some(DialogValue::Text(t)) = values.get("file") {
            self.file = t.trim().to_owned();
        }
        // The typed form's format check, on the value shown.
        civil_engine::points::PointFormat::parse(&self.format).map_err(|e| e.to_string())?;
        let group = self.group_name().map(str::to_owned);
        let mut line = format!("RD_POINTEXPORT FORMAT={}", self.format);
        if let Some(g) = &group {
            // GROUP= reads `_` as a space.
            line += &format!(" GROUP={}", g.replace(' ', "_"));
        }
        if self.full {
            line += " DESC=FULL";
        }
        if !self.file.is_empty() {
            line.push(' ');
            line.push_str(&self.file);
        }
        // The line must read back as the typed form reads it: a value it
        // can't carry asks for another.
        let read = pointexport_args(line.strip_prefix("RD_POINTEXPORT ").unwrap())?;
        if read.file != self.file {
            return Err(format!("'{}': the typed line can't carry this file path (single spaces, no leading #)", self.file));
        }
        if read.group.as_deref().and_then(|g| self.store.group(g)).map(|g| &g.name) != group.as_ref() {
            return Err(format!("'{}': the typed line can't carry this group's name (GROUP= reads _ as a space)", group.as_deref().unwrap_or_default()));
        }
        if read.format != self.format {
            return Err(format!("'{}': the typed line can't carry this point format", self.format));
        }
        if read.full != self.full {
            return Err("the typed line would read another description choice".into());
        }
        if read.group.as_deref().and_then(|g| self.store.group(g)).map(|g| &g.name) != group.as_ref() {
            return Err("the typed line would read another point group".into());
        }
        let pts = self.store.select(read.group.as_deref()).map_err(|e| e.to_string())?;
        if pts.is_empty() {
            return Err("No points to export.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointExportDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTEXPORT  {e}. Fix the values:"),
            None => "RD_POINTEXPORT  Export points:".into(),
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

/// `RD_POINTEXPORT [FORMAT=<PNEZD…>] [GROUP=<name>] [file]`: write the
/// project's points (or a group's) as a comma-separated point file without
/// a header (Civil 3D's Export Points). Default file:
/// `<project>/points/<group or project>.csv`; a relative file goes under
/// `<project>/points/`. The path is printed. Bare,
/// with a project open, [`PointExportDialog`] asks for the format, the
/// points, the descriptions and the file; with no points it says so.
pub fn point_export(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointExportDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points to export. Add some with RD_POINTADD or RD_POINTIMPORT.", p.name)),
            };
        }
        let p = project::current(host)?;
        run_point_export(host, &p, args)
    });
}

/// The typed [`point_export`], on `p` (the dialog's checks use it too).
fn run_point_export(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let PointExportArgs { fmt, format, group, full, file } = pointexport_args(args)?;
    let store = p.points()?;
    let pts = store.select(group.as_deref()).map_err(|e| e.to_string())?;
    if pts.is_empty() {
        return Err("No points to export.".into());
    }
    let path = if file.is_empty() {
        p.dir.join("points").join(format!("{}.csv", project::file_stem(group.as_deref().unwrap_or(&p.name))))
    } else {
        export_path(p, &file)
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let keys = if full { p.desc_keys() } else { Vec::new() };
    let text = civil_engine::points::format_points_with(pts.iter().copied(), &fmt, |q| civil_engine::points::shown_description(&keys, &q.desc));
    civil_engine::history::write(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    host.push_info(&format!("Civil-OCS: exported {} as {} to {}", plural(pts.len(), "point"), format.to_ascii_uppercase(), path.display()));
    Ok(())
}

/// Where a typed export file goes: an absolute path as given, a relative
/// one (`LIST`, `out/pts.csv`) under the project's `points` folder, never
/// the folder OCS was started from (Hunt 53).
fn export_path(p: &Project, file: &str) -> std::path::PathBuf {
    let typed = std::path::Path::new(file);
    if typed.is_absolute() {
        typed.to_path_buf()
    } else {
        p.dir.join("points").join(typed)
    }
}

/// `RD_POINTIMPORT`'s arguments as the typed form reads them.
#[derive(Debug, PartialEq)]
struct PointImportArgs {
    /// FORMAT= as given.
    format: String,
    /// The parsed [`civil_engine::points::PointFormat`].
    fmt: civil_engine::points::PointFormat,
    /// GROUP= as typed; empty is none.
    group: String,
    /// LAYER= as typed, one word; empty is the standard point layers.
    layer: String,
    /// SURFACE= as typed; empty is no surface.
    surface: String,
    /// The file as given; it may hold spaces.
    path: String,
}

impl Default for PointImportArgs {
    fn default() -> Self {
        let format = "PNEZD";
        Self {
            format: format.into(),
            fmt: civil_engine::points::PointFormat::parse(format).expect("PNEZD is a point format"),
            group: String::new(),
            layer: String::new(),
            surface: String::new(),
            path: String::new(),
        }
    }
}

/// `args` as `RD_POINTIMPORT` reads them. Shared with
/// [`PointImportDialog`], so its line reads as the typed form does.
fn point_import_args(args: &str) -> Result<PointImportArgs, String> {
    let mut out = PointImportArgs::default();
    // A whole argument that is a file is the file (the button's case).
    if !args.trim().is_empty() && std::path::Path::new(args).is_file() {
        out.path = args.to_owned();
    } else {
        let mut path = Vec::new();
        for tok in args.split_whitespace() {
            match tok.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("FORMAT") => out.format = v.to_owned(),
                Some((k, v)) if k.eq_ignore_ascii_case("GROUP") => out.group = v.to_owned(),
                Some((k, v)) if k.eq_ignore_ascii_case("LAYER") => out.layer = v.to_owned(),
                Some((k, v)) if k.eq_ignore_ascii_case("SURFACE") => out.surface = v.to_owned(),
                _ => path.push(tok),
            }
        }
        out.path = path.join(" ");
    }
    if out.path.is_empty() {
        return Err("RD_POINTIMPORT needs a file: run it with no arguments for the dialog, or type RD_POINTIMPORT [FORMAT=PNEZD] [GROUP=name] [LAYER=layer] [SURF=name] <path>.".into());
    }
    out.fmt = civil_engine::points::PointFormat::parse(&out.format).map_err(|e| e.to_string())?;
    Ok(out)
}

/// What an import's typed names mean once looked up: the group the points
/// join, the layer they are drawn on, and the surface to make with the
/// group its data come from.
#[derive(Debug, Clone, PartialEq)]
struct ImportPlan {
    group: Option<String>,
    layer: Option<String>,
    /// (surface name, the point group its data come from).
    surface: Option<(String, String)>,
}

/// Resolve `a`'s GROUP and SURFACE against the project: an existing group or
/// surface (find_named's reading), else a new name with `_` as a space.
/// With SURFACE and no GROUP the surface's points come from a group named
/// for it, so its data are exactly this import's.
fn import_plan(a: &PointImportArgs, store: &civil_engine::points::PointStore, surfaces: &[String]) -> Result<ImportPlan, String> {
    let group = match a.group.trim() {
        "" => None,
        g => Some(store.group(g).map_or_else(|| g.replace('_', " "), |x| x.name.clone())),
    };
    let layer = match a.layer.trim() {
        "" => None,
        l => Some(l.to_owned()),
    };
    let surface = match a.surface.trim() {
        "" => None,
        s => {
            let name = match find_named(surfaces, s) {
                Some(i) => surfaces[i].clone(),
                None => {
                    let name = s.replace('_', " ");
                    if name.contains('=') || name.starts_with('#') {
                        return Err(format!("SURF={s}: a surface name can't hold = or start with #"));
                    }
                    name
                }
            };
            let group = group.clone().unwrap_or_else(|| name.clone());
            Some((name, group))
        }
    };
    Ok(ImportPlan { group, layer, surface })
}

/// `RD_POINTIMPORT [FORMAT=<PNEZD…>] [GROUP=<name>] [LAYER=<layer>]
/// [SURFACE=<name>] <file>`: add points from a point file (Civil 3D's
/// Import Points; PNEZD by default, comma, tab or space separated) to the
/// project, optionally into a point group, drawn on a layer, and make a
/// surface from them in the same step. Numbers already used get the next
/// free number. `GROUP` is an existing group (find_named's reading), else a
/// new name with `_` as a space. `LAYER` is one word. `SURFACE` adds the
/// group to an existing points surface and rebuilds it, keeping its other
/// groups, breaklines, contours, objects, style, boundaries and edits (any
/// other kind of surface is refused), else creates one; the points come from `GROUP`, or
/// from a group named for the surface when none is given (so the surface
/// holds exactly this import's points). Bare, with a project open,
/// [`PointImportDialog`] asks for the file and options in two steps.
pub fn point_import(host: &mut dyn HostApi, args: &str) {
    // The ribbon entry is a dropdown item, which can't open the host's file
    // picker; bare, offer the dialog with one.
    if args.trim().is_empty() {
        report(host, |host| {
            let p = project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(PointImportDialog::from_project(&p)?)));
            Ok(())
        });
        return;
    }
    report(host, |host| {
        let p = project::current(host)?;
        run_point_import(host, &p, args)
    });
}

/// The typed [`point_import`], on `p`.
fn run_point_import(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let a = point_import_args(args)?;
    let mut store = p.points()?;
    let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
    let plan = import_plan(&a, &store, &surfaces)?;
    let text = std::fs::read_to_string(&a.path).map_err(|e| format!("Cannot read {}: {e}", a.path))?;
    let (mut pts, warnings) = civil_engine::points::parse_points(&text, &a.fmt).map_err(|e| format!("{}: {e}", a.path))?;
    for w in warnings.iter().take(20) {
        host.push_output(&format!("  warning: {w}"));
    }
    if warnings.len() > 20 {
        host.push_output(&format!("  … and {} more warnings", warnings.len() - 20));
    }
    for pt in &mut pts {
        pt.layer = plan.layer.clone();
    }
    let before = store.clone();
    // With a surface and no group, the points join a group named for
    // the surface (its data are then exactly this import's).
    let join = plan.group.clone().or_else(|| plan.surface.as_ref().map(|(_, g)| g.clone()));
    let (numbers, renumbered) = store.add(pts, join.as_deref());
    key_groups(host, p, &mut store, &numbers);
    p.commit_points(&store)?;
    if renumbered > 0 {
        host.push_output(&format!("  {} {} already used and got the next free number.", plural(renumbered, "point number"), one_or(renumbered, "was", "were")));
    }
    host.push_undo(&undo_cmd("RD_POINTIMPORT"));
    draw_points(host, p, &store, &before.points)?;
    after_points(host, p, &before, &store, &numbers, None);
    refresh_point_views(host, p, Some(&numbers), None);
    host.bump_geometry();
    host.set_dirty();
    let layer = plan.layer.as_ref().map(|l| format!(" on layer '{l}'")).unwrap_or_default();
    host.push_info(&format!(
        "Civil-OCS: imported {}{} into '{}'{} ({} in the project).",
        plural(numbers.len(), "point"),
        join.map(|g| format!(" into group '{g}'")).unwrap_or_default(),
        p.name,
        layer,
        store.points.len()
    ));
    // The surface goes on top of the saved points, in its own undo
    // group; a refusal leaves the import alone and says why.
    if let Some((name, group)) = plan.surface {
        match store.stored_group(&group) {
            Some(g) => {
                let group = g.name.clone();
                report(host, |host| super::surface::surface_from_import(host, p, &name, &group));
            }
            None => host.push_error(&format!("Civil-OCS: no point group named '{group}' for surface '{name}'.")),
        }
    } else if surfaces.is_empty() {
        // With a surface the import went one step on, and the surface's
        // own line says what follows. More points into a project that has
        // its ground are no step: nothing is named.
        next_in_job(host, "RD_POINTIMPORT");
    }
    Ok(())
}

/// How many file rows the import dialog's preview shows.
const IMPORT_PREVIEW_ROWS: usize = 8;

/// Which step of the point import dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportStep {
    File,
    Preview,
}

/// The bare `RD_POINTIMPORT` dialog, in two steps because the host has no
/// on-change hook (API 14 can't refill a dialog while it is open): the file
/// and FORMAT, then a preview of the file's first rows split into the
/// format's columns, the layer, the point group and a surface to make.
/// Changing FORMAT and pressing Import does not add anything: it shows the
/// new split first, and the next Import adds the points. OK dispatches the
/// typed line once (no pick); a value it can't carry reopens with the
/// message.
struct PointImportDialog {
    /// The project's points (for group names) and surfaces, to read a line
    /// back as the typed form would.
    store: civil_engine::points::PointStore,
    surfaces: Vec<String>,
    step: ImportStep,
    file: String,
    format: String,
    /// The parsed format [`Self::headers`] and [`Self::rows`] were made with.
    fmt: Option<civil_engine::points::PointFormat>,
    /// The file as read for the preview.
    text: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    /// Points parsed from the held text with `fmt`.
    points: usize,
    layer: String,
    group: String,
    surface: String,
    /// Shown above the preview after a FORMAT change refreshed it.
    note: Option<String>,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl PointImportDialog {
    fn from_project(p: &Project) -> Result<Self, String> {
        Ok(Self {
            store: p.points()?,
            surfaces: p.surfaces().into_iter().map(|s| s.name).collect(),
            step: ImportStep::File,
            file: String::new(),
            format: "PNEZD".into(),
            fmt: None,
            text: String::new(),
            headers: Vec::new(),
            rows: Vec::new(),
            points: 0,
            layer: String::new(),
            group: String::new(),
            surface: String::new(),
            note: None,
            error: None,
            closed: false,
        })
    }

    /// Split the held file's first rows with `fmt` and show them.
    fn show_preview(&mut self, fmt: civil_engine::points::PointFormat, points: usize) {
        let (headers, rows) = civil_engine::points::preview_rows(&self.text, &fmt, IMPORT_PREVIEW_ROWS);
        self.headers = headers;
        self.rows = rows;
        self.points = points;
        self.fmt = Some(fmt);
    }

    fn dialog(&self) -> DialogDef {
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        match self.step {
            ImportStep::File => {
                let mut d = DialogDef::new("Import Points").width(520.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
                }
                d.with_control(DialogControl::InfoText {
                    text: "Next shows the file's first rows split into the format's columns.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::FilePicker {
                    id: "file".into(),
                    label: "File".into(),
                    default_path: self.file.clone(),
                    filter_name: "Point files".into(),
                    extensions: ["csv", "txt", "pnt", "xyz"].iter().map(|e| e.to_string()).collect(),
                    save: false,
                })
                .with_control(text("format", "Format (columns of P, N, E, Z, D)", &self.format))
                .submit_label("Next")
            }
            ImportStep::Preview => {
                let mut d = DialogDef::new("Import Points").width(640.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
                }
                if let Some(n) = &self.note {
                    d = d.with_control(DialogControl::InfoText { text: n.clone(), align_h: None });
                }
                let list = |v: Vec<String>| if v.is_empty() { "none".to_string() } else { v.join(", ") };
                let groups: Vec<String> = self.store.groups.iter().filter(|g| !g.is_all_points()).map(|g| g.name.clone()).collect();
                let shown = if self.points > self.rows.len() { format!(" The first {} rows are shown.", self.rows.len()) } else { String::new() };
                d.with_control(DialogControl::InfoText {
                    text: format!(
                        "'{}' as {}: {} in the file.{shown} A changed format shows the new split first. Point groups: {}; surfaces: {}.",
                        self.file,
                        self.format,
                        plural(self.points, "point"),
                        list(groups),
                        list(self.surfaces.clone())
                    ),
                    align_h: None,
                })
                .with_control(text("format", "Format (columns of P, N, E, Z, D)", &self.format))
                .with_control(DialogControl::Table {
                    id: "preview".into(),
                    label: Some("Preview:".into()),
                    headers: self.headers.clone(),
                    rows: self.rows.clone(),
                    allow_add: false,
                    allow_delete: false,
                })
                .with_control(super::group_pick::join_list(&super::group_pick::names(&self.store), &self.group))
                .with_control(super::group_pick::join_name(&super::group_pick::names(&self.store), &self.group))
                .with_control(text("surface", "Surface to make (blank: none; no group: one named for it)", &self.surface))
                .with_control(super::dialog_rules::options_group_shown(
                    vec![
                        text("layer", "Layer", &self.layer),
                        DialogControl::InfoText { text: "Blank layer: C-POINTS and C-POINTS-LBL.".into(), align_h: None },
                    ],
                    self.error.is_some() || !self.layer.trim().is_empty(),
                ))
                .submit_label("Import")
            }
        }
    }

    /// Keep step 1's values, then read the file and show its preview.
    fn take_file(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<(), String> {
        if let Some(DialogValue::FilePath(p) | DialogValue::Text(p)) = values.get("file") {
            self.file = p.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("format") {
            self.format = t.trim().to_owned();
        }
        if self.file.is_empty() {
            return Err("Choose a file to import.".into());
        }
        let fmt = civil_engine::points::PointFormat::parse(&self.format).map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(&self.file).map_err(|e| format!("Cannot read {}: {e}", self.file))?;
        let (pts, _) = civil_engine::points::parse_points(&text, &fmt).map_err(|e| format!("{}: {e}", self.file))?;
        let points = pts.len();
        self.text = text;
        self.show_preview(fmt, points);
        self.note = None;
        self.step = ImportStep::Preview;
        Ok(())
    }

    /// Keep step 2's values. `Ok(None)` means the preview was refreshed
    /// (a changed FORMAT) and the dialog shows again; `Ok(Some(line))` is
    /// the typed line to dispatch.
    fn take_preview(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<Option<String>, String> {
        let text = |id: &str, was: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            _ => was.to_owned(),
        };
        let name = |id: &str, was: &str| text(id, was).split_whitespace().collect::<Vec<_>>().join(" ");
        self.format = text("format", &self.format);
        self.layer = text("layer", &self.layer);
        super::group_pick::join_read("group", &super::group_pick::names(&self.store), values, &mut self.group)?;
        self.group = self.group.split_whitespace().collect::<Vec<_>>().join(" ");
        self.surface = name("surface", &self.surface);
        self.note = None;
        let fmt = civil_engine::points::PointFormat::parse(&self.format).map_err(|e| e.to_string())?;
        if self.fmt.as_ref() != Some(&fmt) {
            // The shown preview is for another format: show the new split
            // and let the next Import add the points.
            let (pts, _) = civil_engine::points::parse_points(&self.text, &fmt).map_err(|e| format!("{}: {e}", self.file))?;
            let points = pts.len();
            self.show_preview(fmt, points);
            self.note = Some(format!("Preview updated for FORMAT={}. Press Import to add the points.", self.format));
            return Ok(None);
        }
        if self.layer.chars().any(char::is_whitespace) {
            return Err(format!("'{}': the typed line can't carry a layer name with spaces", self.layer));
        }
        let want_group = match self.group.as_str() {
            "" => None,
            g => Some(self.store.group(g).map_or_else(|| g.replace('_', " "), |x| x.name.clone())),
        };
        let want_surface = match self.surface.as_str() {
            "" => None,
            s => Some(match find_named(&self.surfaces, s) {
                Some(i) => self.surfaces[i].clone(),
                None => {
                    let n = s.replace('_', " ");
                    if n.contains('=') || n.starts_with('#') {
                        return Err(format!("'{}': a surface name can't hold = or start with #", self.surface));
                    }
                    n
                }
            }),
        };
        // The typed line: names one word, a space as `_`.
        let mut line = format!("RD_POINTIMPORT FORMAT={}", self.format);
        if !self.layer.is_empty() {
            line += &format!(" LAYER={}", self.layer);
        }
        if let Some(g) = &want_group {
            line += &format!(" GROUP={}", g.replace(' ', "_"));
        }
        if let Some(s) = &want_surface {
            line += &format!(" SURFACE={}", s.replace(' ', "_"));
        }
        line.push(' ');
        line.push_str(&self.file);
        // Read it back as the command would, so a name the line can't carry
        // asks for another instead of importing into the wrong place.
        let read = point_import_args(line.strip_prefix("RD_POINTIMPORT ").unwrap_or(&line))?;
        if read.path != self.file {
            return Err(format!("'{}': the typed line can't carry this file path (single spaces only)", self.file));
        }
        let got = import_plan(&read, &self.store, &self.surfaces)?;
        if got.layer != (!self.layer.is_empty()).then(|| self.layer.clone()) {
            return Err(format!("'{}': the typed line would read another layer", self.layer));
        }
        if got.group != want_group {
            return Err(format!("'{}': the typed line would read another point group (type _ for a space)", self.group));
        }
        if got.surface.as_ref().map(|(n, _)| n) != want_surface.as_ref() {
            return Err(format!("'{}': the typed line would read another surface (type _ for a space)", self.surface));
        }
        Ok(Some(line))
    }
}

impl InteractiveCommand for PointImportDialog {
    fn prompt(&self) -> String {
        match (&self.error, self.step) {
            (Some(e), _) => format!("RD_POINTIMPORT  {e}. Fix the values:"),
            (None, ImportStep::File) => "RD_POINTIMPORT  Choose a point file:".into(),
            (None, ImportStep::Preview) => "RD_POINTIMPORT  Import points:".into(),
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
        let result = match self.step {
            ImportStep::File => self.take_file(&values).map(|()| None),
            ImportStep::Preview => self.take_preview(&values),
        };
        match result {
            Ok(None) => {
                self.error = None;
                CommandStep::NeedPoint
            }
            Ok(Some(line)) => {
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

/// `RD_DESCKEY <code> [LAYER=] [FULL=] [MARKER=X|PLUS|CIRCLE|DOT] [SIZE=]
/// [GROUP=] [BEFORE=<code>]`, `RD_DESCKEY <code> DEL`, `RD_DESCKEY *`:
/// the project's description key set (Civil 3D's Description Key Sets).
/// A key's code is matched against the first word of the raw description,
/// keys in order, first match wins. `FULL="Edge $1"` (or `FULL=Edge_$1`)
/// is the full description format. Points drawn are redrawn. Bare, with a
/// project open, opens the dialog.
pub fn desc_key(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(DescKeyDialog::new(p.desc_keys()).with_groups(super::group_pick::names_in(&p)))));
            return Ok(());
        }
        let old = p.desc_keys();
        let mut keys = old.clone();
        let Some(what) = apply_desc_key(&mut keys, args)? else {
            if keys.is_empty() {
                host.push_info(&format!("Civil-OCS: project '{}' has no description keys.", p.name));
            }
            for (i, k) in keys.iter().enumerate() {
                let mut parts = Vec::new();
                if let Some(l) = &k.layer {
                    parts.push(format!("layer {l}"));
                }
                if let Some(f) = &k.full {
                    parts.push(format!("full \"{f}\""));
                }
                if let Some(m) = k.marker {
                    parts.push(format!("marker {m:?}"));
                }
                if let Some(z) = k.size {
                    parts.push(format!("size {z}"));
                }
                if let Some(g) = &k.group {
                    parts.push(format!("group {g}"));
                }
                host.push_output(&format!("  {}: {}  {}", i + 1, k.code, parts.join(", ")));
            }
            return Ok(());
        };
        let drawn = points_drawn(host, &p, &[]);
        let projected = !views_projecting(&p.profile_views(), None).is_empty();
        p.commit_desc_keys(&keys)?;
        if drawn || projected {
            host.push_undo(&undo_cmd("RD_DESCKEY"));
        }
        if drawn {
            // Points on a layer no key uses any more go too.
            let store = p.points()?;
            erase_points(host, &draw::point_layers(&old, &store.points));
            draw_points(host, &p, &store, &[])?;
            host.bump_geometry();
            host.set_dirty();
        }
        if projected {
            // Projected point labels show the keys' descriptions.
            refresh_point_views(host, &p, None, None);
            host.set_dirty();
        }
        let redrawn = if drawn { "; points redrawn" } else { "" };
        host.push_info(&format!("Civil-OCS: {what} ({}{redrawn}).", plural(keys.len(), "key")));
        Ok(())
    });
}

/// Apply typed `RD_DESCKEY` arguments to a key set: `None` for the listing
/// form (`*` alone), else the change made as the command reports it. The
/// dialog checks its line with this on a copy, so its refusals are the
/// typed command's own.
fn apply_desc_key(keys: &mut Vec<civil_engine::points::DescKey>, args: &str) -> Result<Option<String>, String> {
    use civil_engine::points::{DescKey, Marker};
    // FULL="…" may hold spaces.
    let (mut args, mut full) = (args.to_owned(), None);
    if let Some(i) = args.to_ascii_uppercase().find("FULL=\"") {
        let end = args[i + 6..].find('"').map(|j| i + 6 + j).ok_or("FULL=\"… has no closing quote")?;
        full = Some(args[i + 6..end].to_owned());
        args.replace_range(i..=end, "");
    }
    let (opts, _, rest) = split_args(&args);
    let words: Vec<&str> = rest.split_whitespace().collect();
    let usage = "Usage: RD_DESCKEY <code> [LAYER=] [FULL=] [MARKER=] [SIZE=] [GROUP=] [BEFORE=<code>], RD_DESCKEY <code> DEL, or RD_DESCKEY *";
    if words.is_empty() {
        // Bare RD_DESCKEY lists the keys; options with no key do nothing.
        return match (opts.is_empty(), full.is_none()) {
            (true, true) => Ok(None),
            _ => Err(usage.into()),
        };
    }
    if words == ["*"] && opts.is_empty() && full.is_none() {
        return Ok(None);
    }
    let del = words.len() == 2 && words[1].eq_ignore_ascii_case("DEL");
    if words.len() != 1 && !del {
        return Err(usage.into());
    }
    let code = words[0].to_owned();
    let at = keys.iter().position(|k| k.code.eq_ignore_ascii_case(&code));
    let what = if del {
        let i = at.ok_or_else(|| format!("No description key '{code}'"))?;
        keys.remove(i);
        format!("removed key '{code}'")
    } else {
        let mut k = DescKey { code: code.clone(), full: full.clone(), ..Default::default() };
        let mut before = None;
        for (o, v) in &opts {
            match o.as_str() {
                "LAYER" => k.layer = Some(v.clone()).filter(|v| !v.is_empty()),
                "FULL" => k.full = Some(v.replace('_', " ")),
                "MARKER" => k.marker = Some(Marker::parse(v).ok_or_else(|| format!("MARKER={v}: X, PLUS, CIRCLE or DOT"))?),
                "SIZE" => k.size = Some(v.parse::<f64>().ok().filter(|z| z.is_finite() && *z > 0.0).ok_or_else(|| format!("SIZE={v}: a size above 0"))?),
                "GROUP" => k.group = Some(v.replace('_', " ")),
                "BEFORE" => before = Some(v.clone()),
                _ => return Err(format!("Unknown option '{o}' (LAYER, FULL, MARKER, SIZE, GROUP, BEFORE)")),
            }
        }
        let replaced = at.map(|i| keys.remove(i)).is_some();
        match before {
            Some(b) => {
                let j = keys.iter().position(|x| x.code.eq_ignore_ascii_case(&b)).ok_or_else(|| format!("BEFORE={b}: no such key"))?;
                keys.insert(j, k);
            }
            None => match at.filter(|_| replaced) {
                Some(i) => keys.insert(i, k),
                None => keys.push(k),
            },
        }
        format!("{} key '{code}'", if replaced { "replaced" } else { "added" })
    };
    Ok(Some(what))
}

/// The fields shown in the description key dialog. `marker` indexes
/// [`MARKERS`]: 0 is no marker set (drawn as X).
#[derive(Debug, Clone, Default, PartialEq)]
struct DescKeyForm {
    code: String,
    layer: String,
    full: String,
    marker: usize,
    size: String,
    group: String,
    before: String,
    delete: bool,
}

impl DescKeyForm {
    /// Key `i`'s fields; BEFORE is the key after it (putting the key before
    /// its successor keeps it in place), blank for the last.
    fn of(keys: &[civil_engine::points::DescKey], i: usize) -> Self {
        use civil_engine::points::Marker;
        let k = &keys[i];
        Self {
            code: k.code.clone(),
            layer: k.layer.clone().unwrap_or_default(),
            full: k.full.clone().unwrap_or_default(),
            marker: match k.marker {
                None => 0,
                Some(Marker::X) => 1,
                Some(Marker::Plus) => 2,
                Some(Marker::Circle) => 3,
                Some(Marker::Dot) => 4,
            },
            size: k.size.map_or(String::new(), |z| z.to_string()),
            group: k.group.clone().unwrap_or_default(),
            before: keys.get(i + 1).map_or(String::new(), |k| k.code.clone()),
            delete: false,
        }
    }
}

const NEW_KEY: &str = "New key…";

/// Which step of the description key dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStep {
    Pick,
    Existing(usize),
    New,
}

/// The bare `RD_DESCKEY` dialog, in two steps like `RD_POINTGROUP`'s (a
/// dialog can't refill itself when a choice changes): the key or "New key…"
/// (skipped with no keys, going straight to a new one), then its fields,
/// filled from the key. OK checks the values on a copy through the typed
/// form itself and dispatches the line it would make; a refusal reopens the
/// step with the error and the values. Cancel at either step changes
/// nothing.
struct DescKeyDialog {
    keys: Vec<civil_engine::points::DescKey>,
    /// The project's point groups, for the list a key's points join.
    groups: Vec<String>,
    step: KeyStep,
    form: DescKeyForm,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl DescKeyDialog {
    /// With the project's point groups.
    fn with_groups(mut self, groups: Vec<String>) -> Self {
        self.groups = groups;
        self
    }

    fn new(keys: Vec<civil_engine::points::DescKey>) -> Self {
        let mut d = Self { keys, groups: Vec::new(), step: KeyStep::Pick, form: DescKeyForm::default(), error: None, closed: false };
        if d.keys.is_empty() {
            d.start_new();
        }
        d
    }

    /// Show key `i`'s fields.
    fn pick(&mut self, i: usize) {
        self.step = KeyStep::Existing(i);
        self.form = DescKeyForm::of(&self.keys, i);
    }

    fn start_new(&mut self) {
        self.step = KeyStep::New;
        self.form = DescKeyForm::default();
    }

    fn dialog(&self) -> DialogDef {
        let choice = |id: &str, label: &str, options: Vec<String>, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: i };
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        match self.step {
            KeyStep::Pick => {
                let mut options: Vec<String> = self.keys.iter().map(|k| k.code.clone()).collect();
                options.push(NEW_KEY.to_string());
                DialogDef::new("Description Keys")
                    .width(420.0)
                    .with_control(DialogControl::InfoText { text: "Pick the description key to change, or make a new one.".into(), align_h: None })
                    .with_control(choice("key", "Description key:", options, 0))
                    .submit_label("Next")
            }
            KeyStep::Existing(i) => {
                let mut d = DialogDef::new("Description Keys").width(480.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
                }
                d = d.with_control(DialogControl::InfoText {
                    text: format!("Description key '{}'. Blank fields are unset; FULL may hold spaces.", self.keys[i].code),
                    align_h: None,
                });
                key_controls(d, &self.form, &self.groups, "Set", true)
            }
            KeyStep::New => {
                let mut d = DialogDef::new("Description Keys").width(480.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
                }
                d = d
                    .with_control(DialogControl::InfoText {
                        text: "New description key. Its code is a pattern matched against the first word of a point's description.".into(),
                        align_h: None,
                    })
                    .with_control(text("code", "Code (EP*, …):", &self.form.code));
                key_controls(d, &self.form, &self.groups, "Create", false)
            }
        }
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the typed form would refuse it. The line is applied to a copy of the
    /// keys and checked with [`apply_desc_key`], as the command would.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str, was: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => was.to_owned(),
        };
        let check = |id: &str, was: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => was,
        };
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        let f = &mut self.form;
        f.layer = text("layer", &f.layer);
        f.full = text("full", &f.full);
        f.marker = choice("marker", MARKERS.len(), f.marker);
        f.size = text("size", &f.size);
        super::group_pick::join_read("group", &self.groups, values, &mut f.group)?;
        f.before = text("before", &f.before);
        f.delete = check("delete", f.delete);
        let new = self.step == KeyStep::New;
        let code = match self.step {
            KeyStep::Existing(i) => self.keys[i].code.clone(),
            KeyStep::New => {
                f.code = text("code", &f.code);
                f.code.clone()
            }
            KeyStep::Pick => return Err("Pick a description key first.".into()),
        };
        if let Some(e) = key_code_refusal(&code) {
            return Err(e);
        }
        if new && self.keys.iter().any(|k| k.code.eq_ignore_ascii_case(&code)) {
            return Err(format!("Description key '{code}' already exists."));
        }
        if !new && f.delete {
            let args = format!("{code} DEL");
            apply_desc_key(&mut self.keys.clone(), &args)?.ok_or("The typed form would list the keys, not delete one.")?;
            return Ok(format!("RD_DESCKEY {args}"));
        }
        let mut opts: Vec<(String, String)> = Vec::new();
        if !f.layer.is_empty() {
            if let Some(e) = typed_word_refusal(&f.layer, "LAYER") {
                return Err(e);
            }
            opts.push(("LAYER".into(), f.layer.clone()));
        }
        if !f.full.is_empty() {
            if f.full.contains('"') {
                return Err(format!("FULL '{}' has a double quote; the typed form sends FULL=\"…\" and can't carry it.", f.full));
            }
            opts.push(("FULL".into(), format!("\"{}\"", f.full)));
        }
        if f.marker > 0 {
            opts.push(("MARKER".into(), MARKERS[f.marker].to_string()));
        }
        if !f.size.is_empty() {
            let z = f.size.parse::<f64>().ok().filter(|z| *z > 0.0 && z.is_finite());
            opts.push(("SIZE".into(), z.ok_or_else(|| format!("SIZE={}: a size above 0", f.size))?.to_string()));
        }
        if !f.group.is_empty() {
            if f.group.contains('_') {
                return Err(format!("GROUP '{}' has an underscore, which the typed form reads as a space; write a space instead.", f.group));
            }
            if f.group.contains('"') {
                return Err(format!("GROUP '{}' has a double quote; the typed form can't carry it.", f.group));
            }
            if f.group.chars().any(|c| c.is_whitespace() && c != ' ') {
                return Err(format!("GROUP '{}' has a tab or line break; the typed form can't carry it.", f.group));
            }
            // A point group's name with spaces goes as `_`, which the typed form reads back.
            opts.push(("GROUP".into(), f.group.replace(' ', "_")));
        }
        if !f.before.is_empty() {
            if let Some(e) = typed_word_refusal(&f.before, "BEFORE") {
                return Err(e);
            }
            opts.push(("BEFORE".into(), f.before.clone()));
        }
        if code == "*" && opts.is_empty() {
            return Err("A code of '*' with nothing set would list the keys, not change one.".into());
        }
        let mut args = code.clone();
        for (k, v) in &opts {
            args.push_str(&format!(" {k}={v}"));
        }
        // Check on a copy, as the typed form would: the key is added,
        // replaced in place or moved before BEFORE.
        apply_desc_key(&mut self.keys.clone(), &args)?.ok_or("The typed form would list the keys, not change one.")?;
        Ok(format!("RD_DESCKEY {args}"))
    }
}

/// The fields shared by both steps of the description key dialog; the
/// delete tick is only for a stored key.
fn key_controls(mut d: DialogDef, f: &DescKeyForm, groups: &[String], submit: &str, stored: bool) -> DialogDef {
    let choice = |id: &str, label: &str, options: Vec<String>, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: i };
    let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
    let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
    d = d
        .with_control(text("layer", "Layer (blank: C-POINTS):", &f.layer))
        .with_control(text("full", "Full description ($*, $0, $1):", &f.full))
        .with_control(choice("marker", "Marker:", MARKERS.map(String::from).to_vec(), f.marker))
        .with_control(text("size", "Marker size (m, blank: alignment label set's text height):", &f.size))
        .with_control(super::group_pick::join_controls("group", "New points join group", groups, &f.group).remove(0))
        .with_control(super::group_pick::join_controls("group", "New points join group", groups, &f.group).remove(1));
    d = if stored {
        d.with_control(text("before", "Move before key (blank: keep its place):", &f.before))
    } else {
        d.with_control(text("before", "Put before key (blank: last):", &f.before))
    };
    if stored {
        d = d.with_control(check("delete", "Delete the key", f.delete));
    }
    d.submit_label(submit)
}

/// Why a typed `RD_DESCKEY` line can't carry this key code, if it can't: the
/// code is one word of the line, so a code with any space, an option's
/// `KEY=`, a `#` pick or `*` alone isn't it. A code with `_` is fine (the
/// typed form keeps it).
fn key_code_refusal(code: &str) -> Option<String> {
    if code.is_empty() {
        return Some("Give the key a code.".into());
    }
    if code.chars().any(char::is_whitespace) {
        return Some(format!("The code '{code}' has a space; the typed form reads the code as one word."));
    }
    if code.starts_with('#') {
        return Some(format!("The code '{code}' starts with '#'; the typed form reads it as a picked object."));
    }
    if let Some((k, _)) = code.split_once('=') {
        if k.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(format!("The code '{code}' reads as an option on the typed form; give another code."));
        }
    }
    None
}

/// Why a value can't ride on a typed line as one word: whitespace splits it
/// and a double quote can start (or close) the line's `FULL="…"`.
fn typed_word_refusal(value: &str, key: &str) -> Option<String> {
    if value.chars().any(char::is_whitespace) {
        return Some(format!("{key} '{value}' has a space, which the typed form reads as a separate word."));
    }
    if value.contains('"') {
        return Some(format!("{key} '{value}' has a double quote, which the typed form reads as the start of FULL=\"…\"."));
    }
    None
}

impl InteractiveCommand for DescKeyDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_DESCKEY  {e}. Fix the values:"),
            None => "RD_DESCKEY  Description key:".into(),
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
        if self.step == KeyStep::Pick {
            match values.get("key") {
                Some(DialogValue::Choice { index, .. }) if *index < self.keys.len() => self.pick(*index),
                _ => self.start_new(),
            }
            return CommandStep::NeedPoint;
        }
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

/// New points join their description keys' point groups.
pub(super) fn key_groups(host: &mut dyn HostApi, p: &Project, store: &mut civil_engine::points::PointStore, numbers: &[u32]) {
    for (g, n) in store.assign_key_groups(&p.desc_keys(), numbers) {
        host.push_output(&format!("  {} added to group '{g}' by their description key.", plural(n, "point")));
    }
}

/// What [`draw_points`] draws for each point: the label set's height, the
/// label scale, the description keys and the point group styles as they
/// are now. The whole-object selection and `RD_MOVE`/`RD_ERASE` build one
/// point's entities again through it to tell which point a drawn marker or
/// label belongs to (all points share one `CIVIL` tag).
pub(crate) struct PointDrawer<'a> {
    height: f64,
    label_scale: f64,
    keys: Vec<civil_engine::points::DescKey>,
    styles: std::collections::HashMap<u32, civil_engine::points::StyleUse<'a>>,
}

impl<'a> PointDrawer<'a> {
    pub(crate) fn new(p: &Project, store: &'a civil_engine::points::PointStore) -> Result<Self, String> {
        // The marker keeps the unscaled height; the labels take the label scale.
        let (height, label_scale) = (p.label_set_unscaled().text_height, p.label_scale());
        let styles = store.point_styles().map_err(|e| format!("Point group styles: {e}"))?;
        Ok(Self { height, label_scale, keys: p.desc_keys(), styles })
    }

    /// The entities of one point; `None` when its group style hides it.
    pub(crate) fn entities(&self, pt: &civil_engine::points::CogoPoint) -> Option<Vec<EntityType>> {
        use civil_engine::points::StyleUse;
        match self.styles.get(&pt.number) {
            Some(StyleUse::Hidden) => None,
            Some(StyleUse::Style(s)) => Some(draw::cogo_point(pt, self.height, self.label_scale, &self.keys, Some(s))),
            None => Some(draw::cogo_point(pt, self.height, self.label_scale, &self.keys, None)),
        }
    }
}

/// Redraw all the project's points, each with its point group style
/// ([`civil_engine::points::PointStore::point_styles`]). Every command that
/// draws points comes through here. `old` is the points as they were before
/// the change, so their layers are erased too (a deleted point's `LAYER=`).
pub(super) fn draw_points(host: &mut dyn HostApi, p: &Project, store: &civil_engine::points::PointStore, old: &[civil_engine::points::CogoPoint]) -> Result<(), String> {
    let drawer = PointDrawer::new(p, store)?;
    draw::ensure_layers(host);
    let layers = draw::point_layers_changed(&drawer.keys, &store.points, old);
    for l in &layers[2..] {
        draw::ensure_layer(host, l, 3);
    }
    erase_points(host, &layers);
    let mut hidden = 0;
    let mut entities = Vec::new();
    for pt in &store.points {
        match drawer.entities(pt) {
            Some(drawn) => entities.extend(drawn),
            None => hidden += 1,
        }
    }
    let n = draw::add_tagged(host, entities, &Tag::points());
    let skipped = if hidden > 0 { format!(" ({hidden} not drawn by their group style)") } else { String::new() };
    host.push_output(&format!("  {} points: {n_entities}{skipped}", store.points.len(), n_entities = plural(n, "entity")));
    Ok(())
}

/// `RD_POINTSTYLE <group> [MARKER=X|PLUS|CIRCLE|DOT] [SIZE=]
/// [LABELSIZE=] [LABELS=num,elev,desc|none] [LABELPOS=NE|NW|SE|SW]
/// [COLOR=<1-255>|<r,g,b>|BYLAYER] [DRAW=on|off] [CLEAR]`: a point group's
/// style (Civil 3D's point group point and label styles). `SIZE` is the
/// marker's and `LABELSIZE` the label text height; `COLOR` colours the
/// marker and the labels (U3). A point in several groups takes the first
/// group in order whose style draws it; a description key's marker, size
/// and layer still win; the group's colour applies on any layer.
/// `MARKER=-`, `SIZE=-`, `LABELSIZE=-`, `LABELPOS=-` and `COLOR=-`
/// go back to the default; `CLEAR` removes the style. The group alone shows its style, `*`
/// (or nothing) every group's. Drawn points are redrawn.
pub fn point_style(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::{LabelPos, Labels, Marker};
    report(host, |host| {
        let (opts, _, rest) = split_args(args);
        let p = project::current(host)?;
        let mut store = p.points()?;
        let (name, clear) = split_clear(&rest, store.groups.iter().map(|g| g.name.as_str()));
        let style_text = |g: &civil_engine::points::PointGroup| g.style.as_ref().map_or("none (drawn as without groups)".to_string(), |s| s.to_string());
        if args.trim().is_empty() && !store.groups.is_empty() {
            let groups = store.groups.iter().map(|g| (g.name.clone(), g.style.clone())).collect();
            host.start_interactive(crate::commands::polished(Box::new(StyleDialog::new(groups))));
            return Ok(());
        }
        if name.is_empty() || name == "*" {
            if !opts.is_empty() || clear {
                return Err("Name the group: RD_POINTSTYLE <group> [options]".into());
            }
            if store.groups.is_empty() {
                host.push_info(&format!("Civil-OCS: project '{}' has no point groups.", p.name));
            }
            for g in &store.groups {
                host.push_output(&format!("  '{}': {}", g.name, style_text(g)));
            }
            return Ok(());
        }
        let i = store.group_index(&name).ok_or_else(|| format!("No point group named '{name}'. Make it with RD_POINTGROUP {} NEW.", name.replace(' ', "_")))?;
        let g = &mut store.groups[i];
        if opts.is_empty() && !clear {
            host.push_info(&format!("Civil-OCS: point group '{}' style: {}.", g.name, style_text(g)));
            return Ok(());
        }
        if clear && !opts.is_empty() {
            return Err("Give CLEAR alone, or options to set.".into());
        }
        if clear {
            g.style = None;
        } else {
            let mut s = g.style.clone().unwrap_or_default();
            for (k, v) in &opts {
                match k.as_str() {
                    "MARKER" if v == "-" => s.marker = None,
                    "MARKER" => s.marker = Some(Marker::parse(v).ok_or_else(|| format!("MARKER={v}: X, PLUS, CIRCLE or DOT"))?),
                    "SIZE" if v == "-" => s.size = None,
                    "SIZE" => s.size = Some(v.parse::<f64>().ok().filter(|z| *z > 0.0 && z.is_finite()).ok_or_else(|| format!("SIZE={v}: a size above 0"))?),
                    "LABELSIZE" if v == "-" => s.label_size = None,
                    "LABELSIZE" => s.label_size = Some(v.parse::<f64>().ok().filter(|z| *z > 0.0 && z.is_finite()).ok_or_else(|| format!("LABELSIZE={v}: a size above 0"))?),
                    "LABELS" => s.labels = Labels::parse(v).map_err(|e| format!("LABELS={v}: {e}"))?,
                    "COLOR" | "COLOUR" if v == "-" => s.color = None,
                    "COLOR" | "COLOUR" => s.color = civil_engine::points::PointColor::parse(v).map_err(|_| format!("COLOR={v}: a colour index 1 to 255, r,g,b (each 0 to 255), or BYLAYER"))?,
                    "LABELPOS" if v == "-" => s.label_pos = LabelPos::NE,
                    "LABELPOS" => s.label_pos = LabelPos::parse(v).ok_or_else(|| format!("LABELPOS={v}: NE, NW, SE or SW"))?,
                    "DRAW" => {
                        s.draw = match v.to_ascii_uppercase().as_str() {
                            "ON" | "YES" | "1" => true,
                            "OFF" | "NO" | "0" => false,
                            _ => return Err(format!("DRAW={v}: on or off")),
                        }
                    }
                    _ => return Err(format!("Unknown option '{k}' (MARKER, SIZE, LABELSIZE, LABELS, LABELPOS, COLOR, DRAW, CLEAR)")),
                }
            }
            g.style = Some(s);
        }
        let (gname, text) = (g.name.clone(), style_text(g));
        store.point_styles().map_err(|e| e.to_string())?;
        let drawn = points_changed(host, &p, &store, "RD_POINTSTYLE")?;
        let redrawn = if drawn { "; points redrawn" } else { "" };
        host.push_info(&format!("Civil-OCS: point group '{gname}' style: {text}{redrawn}."));
        Ok(())
    });
}

/// Splits `RD_POINTSTYLE`'s words into the group name and the `CLEAR` flag.
/// A group name may contain the word Clear ("Clear Zone"), so when all the
/// words name a group they are that name with no flag; otherwise only a last
/// word `CLEAR` is the flag.
fn split_clear<'a>(rest: &str, groups: impl IntoIterator<Item = &'a str>) -> (String, bool) {
    split_flag(rest, "CLEAR", groups)
}

const MARKERS: [&str; 5] = ["Default (X)", "X", "PLUS", "CIRCLE", "DOT"];
const LABEL_POS: [&str; 4] = ["NE", "NW", "SE", "SW"];

/// The bare `RD_POINTSTYLE` dialog. A dialog can't refill itself when its
/// group choice changes, so it comes in two steps: the group (skipped with
/// only one group), then that group's style, filled from what is stored (the
/// defaults when it has none). OK dispatches the full typed form, or `CLEAR`
/// when that is ticked; a bad size reopens the style step with the error and
/// the values as given. Cancel at either step changes nothing.
struct StyleDialog {
    /// Each group's name and stored style.
    groups: Vec<(String, Option<civil_engine::points::PointStyle>)>,
    /// The group picked; `None` while the group step shows.
    group: Option<usize>,
    /// The values shown in the style step.
    marker: usize,
    size: String,
    label_size: String,
    labels: [bool; 3],
    label_pos: usize,
    draw: bool,
    clear: bool,
    /// U3: the group has a colour of its own (else the layer's), and the
    /// colour the picker shows.
    own_color: bool,
    rgb: [u8; 3],
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl StyleDialog {
    /// The picker's colour for a group with none of its own: white.
    const NO_COLOR: [u8; 3] = [255, 255, 255];

    /// The colour as the line carries it: `-` for the layer's; the stored
    /// colour index while the picker still shows it; else `r,g,b`.
    fn color_word(&self, g: usize) -> String {
        if !self.own_color {
            return "-".into();
        }
        let stored = self.groups[g].1.as_ref().and_then(|s| s.color);
        match stored {
            Some(c) if draw::point_color_rgb(c) == Some(self.rgb) => c.to_string(),
            _ => format!("{},{},{}", self.rgb[0], self.rgb[1], self.rgb[2]),
        }
    }

    fn new(groups: Vec<(String, Option<civil_engine::points::PointStyle>)>) -> Self {
        let mut d = Self { groups, group: None, marker: 0, size: String::new(), label_size: String::new(), labels: [true; 3], label_pos: 0, draw: true, clear: false, own_color: false, rgb: Self::NO_COLOR, error: None, closed: false };
        if d.groups.len() == 1 {
            d.pick(0);
        }
        d
    }

    /// Show group `i`'s stored style.
    fn pick(&mut self, i: usize) {
        use civil_engine::points::{LabelPos, Marker};
        let s = self.groups[i].1.clone().unwrap_or_default();
        self.group = Some(i);
        self.marker = match s.marker {
            None => 0,
            Some(Marker::X) => 1,
            Some(Marker::Plus) => 2,
            Some(Marker::Circle) => 3,
            Some(Marker::Dot) => 4,
        };
        self.size = s.size.map_or(String::new(), |z| z.to_string());
        self.label_size = s.label_size.map_or(String::new(), |z| z.to_string());
        self.labels = [s.labels.number, s.labels.elevation, s.labels.desc];
        self.label_pos = [LabelPos::NE, LabelPos::NW, LabelPos::SE, LabelPos::SW].iter().position(|p| *p == s.label_pos).unwrap_or(0);
        self.draw = s.draw;
        self.own_color = s.color.is_some();
        self.rgb = s.color.and_then(draw::point_color_rgb).unwrap_or(Self::NO_COLOR);
        self.clear = false;
    }

    fn dialog(&self) -> DialogDef {
        let choice = |id: &str, label: &str, options: Vec<String>, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: i };
        let Some(g) = self.group else {
            return DialogDef::new("Point Styles")
                .width(400.0)
                .with_control(DialogControl::InfoText { text: "Pick the point group whose style to set.".into(), align_h: None })
                .with_control(choice("group", "Point group:", self.groups.iter().map(|g| g.0.clone()).collect(), 0))
                .submit_label("Next");
        };
        let (name, stored) = &self.groups[g];
        let mut d = DialogDef::new("Point Styles").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not set: {e}"), align_h: None });
        }
        let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
        let now = stored.as_ref().map_or("none (drawn as without groups)".to_string(), |s| s.to_string());
        d.with_control(DialogControl::InfoText { text: format!("Point group '{name}'. Its style now: {now}. Blank marker size: the alignment label set's text height; blank label size: {} m.", civil_engine::points::DEFAULT_LABEL_SIZE), align_h: None })
            .with_control(choice("marker", "Marker:", MARKERS.map(String::from).to_vec(), self.marker))
            .with_control(DialogControl::Text { id: "size".into(), label: "Marker size (m):".into(), default: self.size.clone() })
            .with_control(DialogControl::Text { id: "labelsize".into(), label: "Label size (m):".into(), default: self.label_size.clone() })
            .with_control(check("num", "Label the number", self.labels[0]))
            .with_control(check("elev", "Label the elevation", self.labels[1]))
            .with_control(check("desc", "Label the description", self.labels[2]))
            .with_control(choice("labelpos", "Labels at:", LABEL_POS.map(String::from).to_vec(), self.label_pos))
            .with_control(check("owncolor", "Give the markers and labels a colour of their own (off: the layer's colour)", self.own_color))
            .with_control(DialogControl::Color { id: "color".into(), label: "Colour".into(), default: self.rgb })
            .with_control(check("draw", "Draw the group's points", self.draw))
            .with_control(check("clear", "Clear the style (the rest is ignored)", self.clear))
            .submit_label("Apply")
    }

    /// Keep the submitted style values, then the line to dispatch for them.
    fn take(&mut self, g: usize, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let check = |id: &str, was: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => was,
        };
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.marker = choice("marker", MARKERS.len(), self.marker);
        self.label_pos = choice("labelpos", LABEL_POS.len(), self.label_pos);
        self.size = match values.get("size") {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => self.size.clone(),
        };
        self.label_size = match values.get("labelsize") {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => self.label_size.clone(),
        };
        self.labels = [check("num", self.labels[0]), check("elev", self.labels[1]), check("desc", self.labels[2])];
        self.draw = check("draw", self.draw);
        self.clear = check("clear", self.clear);
        self.own_color = check("owncolor", self.own_color);
        if let Some(DialogValue::Color(rgb)) = values.get("color") {
            self.rgb = *rgb;
        }
        let color = self.color_word(g);
        let name = &self.groups[g].0;
        // The line carries the group as its leading words; = and # would
        // read as an option or a pick there.
        if let Some(e) = rest_name_refusal("point group", name) {
            return Err(e);
        }
        if self.clear {
            return Ok(format!("RD_POINTSTYLE {name} CLEAR"));
        }
        let sized = |text: &str, what: &str| -> Result<String, String> {
            if text.is_empty() {
                return Ok("-".to_string());
            }
            text.parse::<f64>().ok().filter(|z| *z > 0.0 && z.is_finite()).ok_or_else(|| format!("{what} '{text}' is not a size above 0"))?;
            Ok(text.to_string())
        };
        let size = sized(&self.size, "size")?;
        let label_size = sized(&self.label_size, "label size")?;
        let marker = if self.marker == 0 { "-" } else { MARKERS[self.marker] };
        let labels: Vec<&str> = ["num", "elev", "desc"].into_iter().zip(self.labels).filter(|p| p.1).map(|p| p.0).collect();
        let labels = if labels.is_empty() { "none".to_string() } else { labels.join(",") };
        let draw = if self.draw { "on" } else { "off" };
        Ok(format!("RD_POINTSTYLE {name} MARKER={marker} SIZE={size} LABELSIZE={label_size} LABELS={labels} LABELPOS={} COLOR={color} DRAW={draw}", LABEL_POS[self.label_pos]))
    }
}

impl InteractiveCommand for StyleDialog {
    /// A colour chosen in the picker ticks `a colour of their own`: the
    /// pick says what is meant.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        match (event.control_id.as_str(), &event.value) {
            ("color", Some(DialogValue::Color(rgb))) if self.group.is_some() && !self.closed => {
                (self.rgb, self.own_color) = (*rgb, true);
                DialogActionResponse::UpdateValues(std::collections::HashMap::from([("owncolor".to_string(), DialogValue::Bool(true))]))
            }
            _ => DialogActionResponse::None,
        }
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTSTYLE  {e}. Fix the values:"),
            None => "RD_POINTSTYLE  Point style:".into(),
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
        let Some(g) = self.group else {
            let i = match values.get("group") {
                Some(DialogValue::Choice { index, .. }) if *index < self.groups.len() => *index,
                _ => 0,
            };
            self.pick(i);
            return CommandStep::NeedPoint;
        };
        match self.take(g, &values) {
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

/// `RD_POINTDRAW`: redraw the project's points.
pub fn point_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err(format!("RD_POINTDRAW takes no options (got '{}')", args.trim()));
        }
        let p = project::current(host)?;
        let store = p.points()?;
        if store.points.is_empty() {
            return Err(format!("Project '{}' has no points. Import some with RD_POINTIMPORT.", p.name));
        }
        // Bad group styles refuse before the undo group opens.
        store.point_styles().map_err(|e| format!("Point group styles: {e}"))?;
        host.push_undo(&undo_cmd("RD_POINTDRAW"));
        draw_points(host, &p, &store, &[])?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: drew {}.", plural(store.points.len(), "point")));
        Ok(())
    });
}

/// `RD_POINTLIST [LIST]`: how many points, their number range and extents,
/// and the point groups, printed. Bare (as from the ribbon and the Project
/// Browser's List Points button) it also opens a table of every point
/// (U4, [`super::list_dialog::PointListDialog`]); `LIST` only prints.
pub fn point_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let print_only = args.trim().eq_ignore_ascii_case("LIST");
        if !args.trim().is_empty() && !print_only {
            return Err(format!("RD_POINTLIST takes no options but LIST (got '{}')", args.trim()));
        }
        let p = project::current(host)?;
        let store = p.points()?;
        if store.points.is_empty() {
            return Err(format!("Project '{}' has no points. Import some with RD_POINTIMPORT.", p.name));
        }
        let pts = &store.points;
        let (mut n0, mut n1, mut e0, mut e1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        let (mut z0, mut z1) = (f64::MAX, f64::MIN);
        for q in pts {
            (n0, n1, e0, e1) = (n0.min(q.northing), n1.max(q.northing), e0.min(q.easting), e1.max(q.easting));
            if let Some(z) = q.elevation {
                (z0, z1) = (z0.min(z), z1.max(z));
            }
        }
        host.push_output(&format!(
            "  {} points, numbers {} to {}; N {n0:.3} to {n1:.3}, E {e0:.3} to {e1:.3}{}",
            pts.len(),
            pts.first().map_or(0, |q| q.number),
            pts.last().map_or(0, |q| q.number),
            if z0 <= z1 { format!(", elevation {z0:.3} to {z1:.3}") } else { String::new() }
        ));
        for g in &store.groups {
            match store.members(&g.name) {
                Ok(m) => host.push_output(&format!("  group '{}': {} points", g.name, m.len())),
                Err(e) => host.push_output(&format!("  group '{}': {e}", g.name)),
            }
        }
        host.push_info(&format!("Civil-OCS: {} in '{}'.", plural(pts.len(), "point"), p.name));
        if !print_only {
            host.start_interactive(crate::commands::polished(Box::new(super::list_dialog::PointListDialog::new(&store))));
        }
        Ok(())
    });
}

/// Why the built-in group's rule can't be changed; the typed form and its
/// dialog both refuse with this.
fn all_points_rule_refusal() -> String {
    use civil_engine::points::ALL_POINTS_GROUP;
    format!(
        "The built-in '{ALL_POINTS_GROUP}' group holds every point; its rule can't be changed. Give it a style with RD_POINTSTYLE {}.",
        ALL_POINTS_GROUP.replace(' ', "_")
    )
}

/// `RD_POINTGROUP <name> [NUMBERS=<range>] [DESC=<pat>,…] [ELEV=<min>:<max>]
/// [GROUPS=a,b] [ALL] [XNUMBERS=] [XDESC=] [XELEV=] [XGROUPS=] [NEW] [DEL] [LIST]`:
/// a point group's rule (Civil 3D's Point Group Properties). A point is
/// included when it matches any include criterion (numbers, raw
/// description wildcards `*` `?`, an elevation range with either end open,
/// other groups, or all points), and the X… keys exclude in the same way.
/// A key replaces that part of the rule; `KEY=-` clears it (`ALL=-` too).
/// The group's fixed numbers (from imports and GROUP=) stay members.
/// `DEL` deletes the group, not its points; `NEW` makes it empty (or with
/// the rule given), refusing a name in use. Bare, with a project open, opens
/// the two-step dialog; `*` lists every group; a name alone (or `LIST`) shows
/// the rule and members.
pub fn point_group(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::{describe_numbers, PointGroup};
    report(host, |host| {
        let (mut opts, _, rest) = split_args(args);
        let (name, all, del, new) = group_flags(&rest);
        // `RENAME=<new name>` (hunt, pattern 6), `_` for its spaces: taken
        // out here, applied after the rule's keys.
        let rename = opts.iter().position(|(k, _)| k == "RENAME").map(|i| opts.remove(i).1.replace('_', " "));
        let p = project::current(host)?;
        let mut store = p.points()?;
        if args.trim().is_empty() {
            // The typed form still lists with `*` or no name; bare opens the dialog.
            let mut dialog = PointGroupDialog::new(store);
            dialog.in_surfaces = surface_groups(&p);
            host.start_interactive(crate::commands::polished(Box::new(dialog)));
            return Ok(());
        }
        if name.is_empty() || name == "*" {
            if !opts.is_empty() || all.is_some() || del || new {
                return Err("Name the group: RD_POINTGROUP <name> [options]".into());
            }
            if store.groups.is_empty() {
                host.push_info(&format!("Civil-OCS: project '{}' has no point groups.", p.name));
            }
            for g in &store.groups {
                let count = store.members(&g.name).map(|m| format!("{} points", m.len())).unwrap_or_else(|e| e.to_string());
                let rule = if g.include.is_empty() && g.exclude.is_empty() { String::new() } else { format!(" (rule: {})", rule_text(g)) };
                host.push_output(&format!("  '{}': {count}{rule}", g.name));
            }
            return Ok(());
        }
        let before = store.clone();
        // A name being changed or deleted is typed (spaces may go as `_`);
        // a new name clashes only in the same spelling, any case, so a
        // group `A_B` can sit beside `A B`.
        let found = store.group_index(&name);
        let same = store.stored_group_index(&name);
        if new && del {
            return Err("Give NEW or DEL, not both.".into());
        }
        if let Some(to) = &rename {
            if new || del {
                return Err("RENAME= renames a stored group; it does not go with NEW or DEL.".into());
            }
            if found.is_none() {
                return Err(format!("No point group named '{name}'."));
            }
            if let Some(e) = group_name_refusal(to.trim()) {
                return Err(e);
            }
        }
        if new && same.is_some() {
            return Err(format!("Point group '{name}' already exists."));
        }
        if new && opts.is_empty() && all.is_none() {
            // Road's Create Cluster: an empty group, to fill later (GROUP= on imports and new points, or a rule).
            store.push_group(PointGroup { name: name.clone(), ..Default::default() });
            p.commit_points(&store)?;
            host.push_info(&say_the_buttons(&format!("Civil-OCS: made the empty point group '{name}'. Fill it with a rule (RD_POINTGROUP {name} DESC=…), or GROUP={} on RD_POINTIMPORT or RD_POINTADD.", name.replace(' ', "_"))));
            return Ok(());
        }
        if del {
            let Some(i) = found else {
                return Err(format!("No point group named '{name}'."));
            };
            let stored = store.groups[i].name.clone();
            let styled = before.groups.iter().any(|g| g.style.is_some());
            // Hunt 3: the delete went through and left the surfaces built
            // from the group unable to rebuild (`No point group named …`),
            // with nothing said. Refused like a group another group's rule
            // names, with the way out.
            if let Some(e) = group_in_use(&stored, &surfaces_built_from(&p, &stored)) {
                return Err(e);
            }
            store.delete_group(&stored).map_err(|e| e.to_string())?;
            save_groups(host, &p, &store, styled)?;
            // `save_groups` opens the undo group only when styles redraw.
            after_points(host, &p, &before, &store, &[], (!styled).then_some("RD_POINTGROUP"));
            host.push_info(&format!("Civil-OCS: deleted point group '{stored}' (its points are kept)."));
            return Ok(());
        }
        let show = |host: &mut dyn HostApi, store: &civil_engine::points::PointStore, g: &PointGroup| -> Result<(), String> {
            let m = store.members(&g.name).map_err(|e| e.to_string())?;
            if !g.points.is_empty() {
                host.push_output(&format!("  fixed numbers: {}", describe_numbers(&{ let mut f = g.points.clone(); f.sort_unstable(); f.dedup(); f })));
            }
            host.push_output(&format!("  include: {}", g.include));
            host.push_output(&format!("  exclude: {}", g.exclude));
            host.push_output(&format!("  members: {}", if m.is_empty() { "none".to_string() } else { describe_numbers(&m) }));
            if let Some(st) = &g.style {
                host.push_output(&format!("  style: {st}"));
            }
            host.push_info(&format!("Civil-OCS: point group '{}': {}.", g.name, plural(m.len(), "point")));
            Ok(())
        };
        if let (Some(to), true, Some(i)) = (&rename, opts.is_empty() && all.is_none(), found) {
            // A rename alone: the rule is not touched (All Points' rule
            // can't be, and its rename is refused in its own words).
            let (renamed, followers) = rename_group(&p, &mut store, i, to)?;
            let styled = store.groups.iter().any(|g| g.style.is_some());
            // One save of the version history: the store and what names
            // the group go back together.
            p.point_save(&followers.files(&p), || {
                save_groups(host, &p, &store, styled)?;
                followers.save(host, &p);
                Ok(())
            })?;
            // Against the old store under the new name: a rename alone
            // changes no surface's points, so none goes out of date.
            after_points(host, &p, &followers.before(&before), &store, &[], (!styled).then_some("RD_POINTGROUP"));
            host.push_info(&renamed);
            return Ok(());
        }
        if opts.is_empty() && all.is_none() {
            let g = found.map(|i| store.groups[i].clone()).ok_or_else(|| format!("No point group named '{name}'. Give a rule to make one, e.g. RD_POINTGROUP {name} DESC=EP*, or RD_POINTGROUP {name} NEW for an empty one."))?;
            return show(host, &store, &g);
        }
        let existed = !new && found.is_some();
        let i = match (new, found) {
            (false, Some(i)) => i,
            _ => store.push_group(PointGroup { name: name.clone(), ..Default::default() }),
        };
        if store.groups[i].is_all_points() {
            return Err(all_points_rule_refusal());
        }
        let known: Vec<String> = store.groups.iter().map(|g| g.name.clone()).collect();
        let g = &mut store.groups[i];
        if let Some(a) = all {
            g.include.all = a;
        }
        apply_group_opts(g, &opts, &known)?;
        // Unknown groups and loops are refused before saving.
        store.check_groups().map_err(|e| e.to_string())?;
        // The rule first, then the new name (the dialog's Name field).
        let renamed = match &rename {
            Some(to) => Some(rename_group(&p, &mut store, i, to)?),
            None => None,
        };
        let styled = store.groups.iter().any(|g| g.style.is_some());
        // One save of the version history, with what follows a rename.
        let files = renamed.as_ref().map_or_else(|| vec![p.dir.join("points.json")], |(_, followers)| followers.files(&p));
        p.point_save(&files, || {
            save_groups(host, &p, &store, styled)?;
            if let Some((_, followers)) = &renamed {
                followers.save(host, &p);
            }
            Ok(())
        })?;
        // The surfaces are compared under the group's new name, so only
        // the rule's change (not the rename) marks one out of date.
        let before = match &renamed {
            Some((line, followers)) => {
                host.push_output(&format!("  {}", line.trim_start_matches("Civil-OCS: ")));
                followers.before(&before)
            }
            None => before,
        };
        let g = store.groups[i].clone();
        host.push_output(&format!("  {} point group '{}'.", if existed { "Changed" } else { "Made" }, g.name));
        // `save_groups` opens the undo group only when styles redraw.
        after_points(host, &p, &before, &store, &[], (!styled).then_some("RD_POINTGROUP"));
        show(host, &store, &g)
    });
}

/// What names a renamed point group outside the point store: the
/// description keys that put new points in it, the surfaces built from it
/// and the report templates that list it. Written by [`Self::save`] once
/// the store itself is saved, so a refused store leaves them as they were.
struct GroupFollowers {
    old: String,
    new: String,
    keys: Option<Vec<civil_engine::points::DescKey>>,
    surfaces: Vec<civil_engine::surface::SurfaceData>,
    templates: Vec<(String, civil_engine::report_creator::Template)>,
}

impl GroupFollowers {
    /// Every file a rename writes, the point store first: the files of
    /// its one save in the version history.
    fn files(&self, p: &Project) -> Vec<std::path::PathBuf> {
        let core = p.core();
        let mut files = vec![p.dir.join("points.json")];
        if self.keys.is_some() {
            files.push(p.dir.join("desckeys.json"));
        }
        files.extend(self.surfaces.iter().map(|s| core.surface_path(&s.name)));
        let templates = civil_engine::report_creator::templates_dir(&p.dir);
        files.extend(self.templates.iter().map(|(name, _)| civil_engine::report_creator::template_path(&templates, name)));
        files
    }

    /// Save them. One that can't be written is said, not a refusal: the
    /// group is renamed by then.
    fn save(&self, host: &mut dyn HostApi, p: &Project) {
        let mut failed = Vec::new();
        if let Some(keys) = &self.keys {
            if let Err(e) = p.commit_desc_keys(keys) {
                failed.push(format!("the description keys ({e})"));
            }
        }
        for s in &self.surfaces {
            if let Err(e) = p.save_surface(s) {
                failed.push(format!("surface '{}' ({e})", s.name));
            }
        }
        for (name, t) in &self.templates {
            if let Err(e) = civil_engine::report_creator::save_template(&p.dir, name, t) {
                failed.push(format!("report template '{name}' ({e})"));
            }
        }
        if !failed.is_empty() {
            host.push_output(&format!("  Still naming '{}' (not written): {}. Set the group there by hand.", self.old, failed.join("; ")));
        }
    }

    /// `before` with the group under its new name, to compare the surfaces'
    /// points with: the rename itself moves no point.
    fn before(&self, before: &civil_engine::points::PointStore) -> civil_engine::points::PointStore {
        let mut was = before.clone();
        let _ = was.rename_group(&self.old, &self.new);
        was
    }
}

/// The surfaces built from point group `group` (`RD_SURFCREATE GROUP=`,
/// `RD_SURFADDGROUP`), by name.
fn surfaces_built_from(p: &Project, group: &str) -> Vec<String> {
    surface_groups(p).into_iter().filter(|(_, g)| g.eq_ignore_ascii_case(group)).map(|(s, _)| s).collect()
}

/// Every (surface, point group it is built from) of the project, for the
/// Point Groups dialog's own check before it dispatches a delete.
fn surface_groups(p: &Project) -> Vec<(String, String)> {
    use civil_engine::surface::Definition;
    let mut out = Vec::new();
    for s in p.surfaces() {
        if let Definition::Points { groups, .. } = &s.definition {
            out.extend(groups.iter().map(|g| (s.name.clone(), g.clone())));
        }
    }
    out
}

/// The refusal of deleting point group `group` while `surfaces` are built
/// from it; `None` when none is.
fn group_in_use(group: &str, surfaces: &[String]) -> Option<String> {
    if surfaces.is_empty() {
        return None;
    }
    Some(format!(
        "Point group '{group}' is used by {} {} (built from it); take the group out of {} first (RD_SURFADDGROUP <surface> REMOVE={}), or delete {}.",
        one_or(surfaces.len(), "surface", "surfaces"),
        surfaces.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "),
        one_or(surfaces.len(), "that surface", "those surfaces"),
        group.replace(' ', "_"),
        one_or(surfaces.len(), "it", "them"),
    ))
}

/// Rename group `i` of `store` to `to` with everything that names it: the
/// other groups' rules (in the store), and what [`GroupFollowers`] holds
/// (description keys, surfaces, report templates). Nothing is written
/// here: the caller saves the store, then the followers. Returns the
/// message and the followers.
fn rename_group(p: &Project, store: &mut civil_engine::points::PointStore, i: usize, to: &str) -> Result<(String, GroupFollowers), String> {
    use civil_engine::report_creator as rc;
    use civil_engine::surface::Definition;
    let old = store.groups[i].name.clone();
    let stored = store.rename_group(&old, to).map_err(|e| e.to_string())?;
    let new = store.groups[i].name.clone();
    if new == stored {
        return Err(format!("The point group is already called '{new}'."));
    }
    let mut keys = p.desc_keys();
    let mut changed = false;
    for k in keys.iter_mut().filter(|k| k.group.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(&stored))) {
        k.group = Some(new.clone());
        changed = true;
    }
    let mut surfaces = Vec::new();
    for mut s in p.surfaces() {
        let Definition::Points { groups, .. } = &mut s.definition else { continue };
        let mut hit = false;
        for g in groups.iter_mut().filter(|g| g.eq_ignore_ascii_case(&stored)) {
            g.clone_from(&new);
            hit = true;
        }
        if hit {
            surfaces.push(s);
        }
    }
    // A points report template names its group (typed, `_` for a space).
    let mut templates = Vec::new();
    for name in rc::template_names(&p.dir) {
        let Ok((real, mut t)) = rc::load_template(&p.dir, &name) else { continue };
        let names_it = t.params.group.as_deref().is_some_and(|g| g.trim().eq_ignore_ascii_case(&stored) || g.trim().replace('_', " ").eq_ignore_ascii_case(&stored));
        if t.source == rc::sources::SourceKind::Points && names_it {
            t.params.group = Some(new.clone());
            templates.push((real, t));
        }
    }
    let mut also = String::new();
    if !surfaces.is_empty() {
        also += &format!(" Surfaces built from it now name it: {}.", surfaces.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "));
    }
    if !templates.is_empty() {
        also += &format!(" Report templates that list it now name it: {}.", templates.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "));
    }
    let message = format!("Civil-OCS: renamed point group '{stored}' to '{new}' (its points and style are kept).{also}");
    Ok((message, GroupFollowers { old: stored, new, keys: changed.then_some(keys), surfaces, templates }))
}

/// `RD_POINTGROUP`'s words apart from the options: the group name and the
/// `ALL`, `DEL` and `NEW` flags (`LIST` is left out: a name alone lists).
fn group_flags(rest: &str) -> (String, Option<bool>, bool, bool) {
    let mut words: Vec<&str> = Vec::new();
    let (mut all, mut del, mut new) = (None, false, false);
    for w in rest.split_whitespace() {
        match w {
            "ALL" => all = Some(true),
            "DEL" => del = true,
            "NEW" => new = true,
            "LIST" => {}
            _ => words.push(w),
        }
    }
    (words.join(" "), all, del, new)
}

/// Apply `RD_POINTGROUP`'s `KEY=value` words to a group's rule, in order.
/// `known` is every group's stored name, so a typed `GROUPS=` reference is
/// kept under the spelling the rule will find (find_named). Shared by the
/// typed form and its dialog.
fn apply_group_opts(g: &mut civil_engine::points::PointGroup, opts: &[(String, String)], known: &[String]) -> Result<(), String> {
    use civil_engine::points::{parse_range, Rule};
    for (k, v) in opts {
        let (rule, key): (&mut Rule, &str) = match k.strip_prefix('X') {
            Some(rest) if ["NUMBERS", "DESC", "ELEV", "GROUPS"].contains(&rest) => (&mut g.exclude, rest),
            _ => (&mut g.include, k.as_str()),
        };
        let clear = v == "-";
        match key {
            "NUMBERS" => {
                rule.numbers = if clear { None } else { parse_range(v).map_err(|e| format!("{k}={v}: {e}"))?; Some(v.clone()) };
            }
            "DESC" => rule.desc = if clear { Vec::new() } else { v.split(',').filter(|t| !t.is_empty()).map(|t| t.replace('_', " ")).collect() },
            "ELEV" => {
                rule.elev = if clear {
                    None
                } else {
                    let (lo, hi) = v.split_once(':').ok_or_else(|| format!("{k}={v}: write <min>:<max>, either may be empty"))?;
                    let num = |t: &str| if t.is_empty() { Ok(None) } else { t.parse::<f64>().ok().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("{k}={v}: '{t}' is not a number")) };
                    let (lo, hi) = (num(lo)?, num(hi)?);
                    if lo.is_none() && hi.is_none() {
                        return Err(format!("{k}={v}: give at least one end"));
                    }
                    if let (Some(a), Some(b)) = (lo, hi) {
                        if a > b {
                            return Err(format!("{k}={v}: the minimum is above the maximum"));
                        }
                    }
                    Some((lo, hi))
                }
            }
            "GROUPS" => rule.groups = if clear { Vec::new() } else { v.split(',').filter(|t| !t.is_empty()).map(|t| find_named(known, t).map_or_else(|| t.replace('_', " "), |i| known[i].clone())).collect() },
            "ALL" if clear => rule.all = false,
            _ => return Err(format!("Unknown option '{k}' (NUMBERS, DESC, ELEV, GROUPS, their X… forms, ALL, DEL, LIST)")),
        }
    }
    Ok(())
}

/// Why a typed `RD_POINTGROUP` line can't carry this group name, if it
/// can't: the rest of the line is the name, so a word that reads as an
/// option, a flag or a `#` pick isn't part of it, and an empty name or `*`
/// lists the groups instead.
fn group_name_refusal(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Give the group a name.".into());
    }
    if name == "*" {
        return Some("'*' lists the groups; give the group a name.".into());
    }
    for w in name.split_whitespace() {
        if matches!(w, "ALL" | "DEL" | "NEW" | "LIST") {
            return Some(format!("The group name has the word '{w}', which the typed form reads as an option."));
        }
        if w.starts_with('#') {
            return Some(format!("The group name has '{w}', which the typed form reads as a picked object."));
        }
        if let Some((k, _)) = w.split_once('=') {
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()) {
                return Some(format!("The group name has '{w}', which the typed form reads as an option."));
            }
        }
    }
    None
}

/// `NUMBERS` or `XNUMBERS` as a typed value: the range with all spaces
/// removed, or `-` to clear it. `split_args` splits the line on spaces, so
/// `10-20, 25` has to go out as `10-20,25` or the `25` reads as a new word.
fn numbers_value(field: &str, key: &str) -> Result<String, String> {
    let v: String = field.split_whitespace().collect();
    if v.is_empty() || v == "-" {
        return Ok("-".into());
    }
    civil_engine::points::parse_range(&v).map_err(|e| format!("{key}={v}: {e}"))?;
    Ok(v)
}

/// `DESC` (or `XDESC`) as a typed value: the words separated by commas, a
/// space sent as `_` (which the typed form reads back as a space). A word
/// with an underscore can't be sent: the typed form reads it as a space too.
fn list_value(field: &str, key: &str) -> Result<String, String> {
    let words: Vec<&str> = field.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Ok("-".into());
    }
    let mut out = Vec::with_capacity(words.len());
    for w in words {
        if w.contains('_') {
            return Err(format!(
                "{key} '{w}' has an underscore, which the typed form reads as a space, so it can't be sent back unchanged; write '{}' for a space.",
                w.replace('_', " ")
            ));
        }
        out.push(w.replace(' ', "_"));
    }
    Ok(out.join(","))
}

/// `GROUPS`/`XGROUPS` as a typed value: each word names a stored group, so
/// its real `_` goes as it is. A word is refused when the typed form would
/// read another group than the one it names (a spaced spelling beside an
/// underscore one), or no group at all.
fn groups_value(field: &str, key: &str, known: &[String]) -> Result<String, String> {
    let words: Vec<&str> = field.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Ok("-".into());
    }
    let resolve = |w: &str| find_named(known, w).map(|i| known[i].as_str());
    let mut out = Vec::with_capacity(words.len());
    for w in words {
        let Some(token) = carried_token(w) else {
            return Err(format!("{key} '{w}': the typed line can't carry this (one word: single spaces; no = or #)"));
        };
        match (resolve(w), resolve(&token)) {
            (Some(named), Some(read)) if named == read => out.push(token),
            (Some(_), Some(read)) => return Err(format!("{key} '{w}': its token would find the group '{read}'")),
            // No such group: the typed check below says so.
            _ => out.push(token),
        }
    }
    Ok(out.join(","))
}

/// `ELEV` or `XELEV` as a typed value from its two fields: `<min>:<max>`
/// with either end left blank, or `-` when both are blank. The typed form's
/// checks are kept.
fn elev_value(lo: &str, hi: &str, key: &str) -> Result<String, String> {
    let (lo, hi) = (lo.trim(), hi.trim());
    if lo.is_empty() && hi.is_empty() {
        return Ok("-".into());
    }
    let shown = format!("{key}={lo}:{hi}");
    let num = |t: &str| if t.is_empty() { Ok(None) } else { t.parse::<f64>().ok().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("{shown}: '{t}' is not a number")) };
    let (a, b) = (num(lo)?, num(hi)?);
    if let (Some(a), Some(b)) = (a, b) {
        if a > b {
            return Err(format!("{shown}: the minimum is above the maximum"));
        }
    }
    Ok(format!("{lo}:{hi}"))
}

/// The values shown in the rule step of the point group dialog.
#[derive(Debug, Clone, Default, PartialEq)]
struct GroupForm {
    name: String,
    numbers: String,
    desc: String,
    elev_min: String,
    elev_max: String,
    groups: String,
    all: bool,
    xnumbers: String,
    xdesc: String,
    xelev_min: String,
    xelev_max: String,
    xgroups: String,
    delete: bool,
}

impl GroupForm {
    /// The stored rule, as the fields show it.
    fn of(g: &civil_engine::points::PointGroup) -> Self {
        let pair = |e: &Option<(Option<f64>, Option<f64>)>| match e {
            Some((lo, hi)) => (lo.map_or(String::new(), |z| z.to_string()), hi.map_or(String::new(), |z| z.to_string())),
            None => (String::new(), String::new()),
        };
        let (elev_min, elev_max) = pair(&g.include.elev);
        let (xelev_min, xelev_max) = pair(&g.exclude.elev);
        Self {
            name: g.name.clone(),
            numbers: g.include.numbers.clone().unwrap_or_default(),
            desc: g.include.desc.join(", "),
            elev_min,
            elev_max,
            groups: g.include.groups.join(", "),
            all: g.include.all,
            xnumbers: g.exclude.numbers.clone().unwrap_or_default(),
            xdesc: g.exclude.desc.join(", "),
            xelev_min,
            xelev_max,
            xgroups: g.exclude.groups.join(", "),
            delete: false,
        }
    }
}

const NEW_GROUP: &str = "New group…";

/// Which step of the point group dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupStep {
    Pick,
    Existing(usize),
    New,
}

/// The bare `RD_POINTGROUP` dialog, in two steps like `RD_POINTSTYLE`'s (a
/// dialog can't refill itself when a choice changes): the group or "New
/// group…" (skipped with no groups, going straight to a new one), then its
/// rule, filled from what is stored. OK checks the values on a copy as the
/// command would and dispatches the full typed form, an emptied field as
/// `KEY=-`; a refusal reopens the rule step with the error and the values.
/// Cancel at either step changes nothing.
struct PointGroupDialog {
    store: civil_engine::points::PointStore,
    step: GroupStep,
    form: GroupForm,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// Every (surface, group it is built from): a delete of such a group
    /// is refused here as the command refuses it (see [`group_in_use`]).
    in_surfaces: Vec<(String, String)>,
}

impl PointGroupDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        let mut d = Self { store, step: GroupStep::Pick, form: GroupForm::default(), error: None, closed: false, in_surfaces: Vec::new() };
        if d.store.groups.is_empty() {
            d.start_new();
        }
        d
    }

    /// The groups the rule shown can name: every group but the built-in
    /// All Points (the `Every point` tick says it) and the group itself.
    fn others(&self) -> Vec<String> {
        let me = match self.step {
            GroupStep::Existing(i) => Some(self.store.groups[i].name.as_str()),
            _ => None,
        };
        self.store.groups.iter().filter(|g| !g.is_all_points() && Some(g.name.as_str()) != me).map(|g| g.name.clone()).collect()
    }

    /// Show group `i`'s stored rule.
    fn pick(&mut self, i: usize) {
        self.step = GroupStep::Existing(i);
        self.form = GroupForm::of(&self.store.groups[i]);
    }

    fn start_new(&mut self) {
        self.step = GroupStep::New;
        self.form = GroupForm::default();
        // The name a new group is suggested (`Group <n>`, a free one).
        let names: Vec<String> = self.store.groups.iter().map(|g| g.name.clone()).collect();
        self.form.name = super::group_pick::new_name(&names);
    }

    fn dialog(&self) -> DialogDef {
        let choice = |id: &str, label: &str, options: Vec<String>, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: i };
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        match self.step {
            GroupStep::Pick => {
                let mut options: Vec<String> = self.store.groups.iter().map(|g| g.name.clone()).collect();
                options.push(NEW_GROUP.to_string());
                DialogDef::new("Point Groups")
                    .width(420.0)
                    .with_control(DialogControl::InfoText { text: "Pick the point group to change, or make a new one.".into(), align_h: None })
                    .with_control(choice("group", "Point group:", options, 0))
                    .submit_label("Next")
            }
            GroupStep::Existing(i) => {
                let mut d = DialogDef::new("Point Groups").width(480.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
                }
                d = d.with_control(DialogControl::InfoText {
                    text: format!("Point group '{}'. Empty a field to clear that part of the rule; lists are comma separated.", self.store.groups[i].name),
                    align_h: None,
                });
                // Hunt (pattern 6): the name is a field, so a group is
                // renamed where it is changed (All Points keeps its name).
                if !self.store.groups[i].is_all_points() {
                    d = d.with_control(text("name", "Name:", &self.form.name));
                }
                rule_controls(d, &self.form, &self.others(), "Set", true)
            }
            GroupStep::New => {
                let mut d = DialogDef::new("Point Groups").width(480.0);
                if let Some(e) = &self.error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
                }
                d = d.with_control(DialogControl::InfoText {
                    text: "New point group. Without a rule it starts empty; fill it later with GROUP= or a rule.".into(),
                    align_h: None,
                })
                .with_control(text("name", "Name:", &self.form.name));
                rule_controls(d, &self.form, &self.others(), "Create", false)
            }
        }
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str, was: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => was.to_owned(),
        };
        let check = |id: &str, was: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => was,
        };
        let others = self.others();
        let f = &mut self.form;
        f.name = text("name", &f.name);
        f.numbers = text("numbers", &f.numbers);
        f.desc = text("desc", &f.desc);
        f.elev_min = text("elevmin", &f.elev_min);
        f.elev_max = text("elevmax", &f.elev_max);
        f.groups = text("groups", &f.groups);
        super::group_pick::ticks_read("G", &others, values, &mut f.groups);
        f.all = check("all", f.all);
        f.xnumbers = text("xnumbers", &f.xnumbers);
        f.xdesc = text("xdesc", &f.xdesc);
        f.xelev_min = text("xelevmin", &f.xelev_min);
        f.xelev_max = text("xelevmax", &f.xelev_max);
        f.xgroups = text("xgroups", &f.xgroups);
        super::group_pick::ticks_read("XG", &others, values, &mut f.xgroups);
        f.delete = check("delete", f.delete);
        let new = self.step == GroupStep::New;
        let name = match self.step {
            GroupStep::Existing(i) => self.store.groups[i].name.clone(),
            GroupStep::New => f.name.split_whitespace().collect::<Vec<_>>().join(" "),
            GroupStep::Pick => return Err("Pick a point group first.".into()),
        };
        if let Some(e) = group_name_refusal(&name) {
            return Err(e);
        }
        if new {
            if self.store.stored_group_index(&name).is_some() {
                return Err(format!("Point group '{name}' already exists."));
            }
        } else if name.split_whitespace().collect::<Vec<_>>().join(" ") != name {
            // The typed form joins the name's words with single spaces; a
            // stored name with extra spaces would come back as another name.
            return Err(format!("The group name '{name}' has extra spaces; the typed form would make a new group."));
        }
        if !new && f.delete {
            let mut check = self.store.clone();
            check.delete_group(&name).map_err(|e| e.to_string())?;
            let users: Vec<String> = self.in_surfaces.iter().filter(|(_, g)| g.eq_ignore_ascii_case(&name)).map(|(s, _)| s.clone()).collect();
            if let Some(e) = group_in_use(&name, &users) {
                return Err(e);
            }
            return Ok(format!("RD_POINTGROUP {name} DEL"));
        }
        // A stored group whose Name field was changed is renamed, after
        // its rule: checked here as the command will.
        let to = f.name.split_whitespace().collect::<Vec<_>>().join(" ");
        let rename = match self.step {
            GroupStep::Existing(_) if !to.is_empty() && to != name => {
                if let Some(e) = group_name_refusal(&to) {
                    return Err(e);
                }
                if to.contains('_') {
                    return Err(format!("'{to}': the typed line reads _ as a space; give the name without it."));
                }
                self.store.clone().rename_group(&name, &to).map_err(|e| e.to_string())?;
                Some(to)
            }
            _ => None,
        };
        // Check on a copy, as the typed form would: the new group, ALL, then
        // the keys, then every group resolves. The rule's group references
        // are checked against that same list of names.
        let mut store = self.store.clone();
        let i = match self.step {
            GroupStep::Existing(i) => i,
            _ => store.push_group(civil_engine::points::PointGroup { name: name.clone(), ..Default::default() }),
        };
        if store.groups[i].is_all_points() {
            // The typed form would refuse this line; refuse it here instead of
            // dispatching it, so the dialog reopens with the message.
            return Err(all_points_rule_refusal());
        }
        let known: Vec<String> = store.groups.iter().map(|g| g.name.clone()).collect();
        let opts: Vec<(String, String)> = [
            Some(("NUMBERS".to_string(), numbers_value(&f.numbers, "NUMBERS")?)),
            Some(("DESC".to_string(), list_value(&f.desc, "DESC")?)),
            Some(("ELEV".to_string(), elev_value(&f.elev_min, &f.elev_max, "ELEV")?)),
            Some(("GROUPS".to_string(), groups_value(&f.groups, "GROUPS", &known)?)),
            if f.all { None } else { Some(("ALL".to_string(), "-".to_string())) },
            Some(("XNUMBERS".to_string(), numbers_value(&f.xnumbers, "XNUMBERS")?)),
            Some(("XDESC".to_string(), list_value(&f.xdesc, "XDESC")?)),
            Some(("XELEV".to_string(), elev_value(&f.xelev_min, &f.xelev_max, "XELEV")?)),
            Some(("XGROUPS".to_string(), groups_value(&f.xgroups, "XGROUPS", &known)?)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let g = &mut store.groups[i];
        if f.all {
            g.include.all = true;
        }
        apply_group_opts(g, &opts, &known)?;
        store.check_groups().map_err(|e| e.to_string())?;
        let mut line = format!("RD_POINTGROUP {name}");
        if new {
            line.push_str(" NEW");
        }
        if f.all {
            line.push_str(" ALL");
        }
        for (k, v) in &opts {
            line.push_str(&format!(" {k}={v}"));
        }
        if let Some(to) = rename {
            line.push_str(&format!(" RENAME={}", to.replace(' ', "_")));
        }
        Ok(line)
    }
}

/// The rule fields of the point group dialog: the include criteria, the
/// exclusion criteria and, for a stored group, the delete tick.
/// The other groups a rule can take or leave out, a tick each (U5). With
/// no other group in the project there is nothing to tick: a line says so.
fn group_ticks(prefix: &str, title: &str, others: &[String], chosen: &str) -> DialogControl {
    if others.is_empty() {
        return DialogControl::InfoText { text: "Other point groups: none in the project.".into(), align_h: None };
    }
    super::group_pick::ticks(prefix, title, others, chosen)
}

fn rule_controls(mut d: DialogDef, f: &GroupForm, others: &[String], submit: &str, delete: bool) -> DialogDef {
    let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
    let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
    d = d
        .with_control(DialogControl::InfoText { text: "Include points that match any of:".into(), align_h: None })
        .with_control(text("numbers", "Numbers (10-20,25):", &f.numbers))
        .with_control(text("desc", "Descriptions (EP*, …):", &f.desc))
        .with_control(text("elevmin", "Elevation from (m):", &f.elev_min))
        .with_control(text("elevmax", "Elevation to (m):", &f.elev_max))
        .with_control(group_ticks("G", "Points of these groups", others, &f.groups))
        .with_control(check("all", "Every point", f.all))
        .with_control(DialogControl::InfoText { text: "Exclude points that match any of:".into(), align_h: None })
        .with_control(text("xnumbers", "Numbers:", &f.xnumbers))
        .with_control(text("xdesc", "Descriptions:", &f.xdesc))
        .with_control(text("xelevmin", "Elevation from (m):", &f.xelev_min))
        .with_control(text("xelevmax", "Elevation to (m):", &f.xelev_max))
        .with_control(group_ticks("XG", "Points of these groups", others, &f.xgroups));
    if delete {
        d = d.with_control(check("delete", "Delete the group (its points are kept)", f.delete));
    }
    d.submit_label(submit)
}

impl InteractiveCommand for PointGroupDialog {
    /// Tick All, Untick All and the filter of the two lists of other
    /// groups (the rule's, and the exclusion's).
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || self.step == GroupStep::Pick {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let others = self.others();
        // The exclusion's ids start with the rule's prefix too: it first.
        if let Some(answer) = super::group_pick::ticks_action("XG", &others, &mut self.form.xgroups, &event) {
            return answer;
        }
        super::group_pick::ticks_action("G", &others, &mut self.form.groups, &event).unwrap_or(ocs_plugin_api::dialog::DialogActionResponse::None)
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTGROUP  {e}. Fix the values:"),
            None => "RD_POINTGROUP  Point group:".into(),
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
        if self.step == GroupStep::Pick {
            match values.get("group") {
                Some(DialogValue::Choice { index, .. }) if *index < self.store.groups.len() => self.pick(*index),
                _ => self.start_new(),
            }
            return CommandStep::NeedPoint;
        }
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

/// Save a group change; with group styles in play the drawing depends on
/// membership, so drawn points are redrawn too.
fn save_groups(host: &mut dyn HostApi, p: &Project, store: &civil_engine::points::PointStore, styled: bool) -> Result<(), String> {
    if styled {
        points_changed(host, p, store, "RD_POINTGROUP").map(|_| ())
    } else {
        p.commit_points(store)
    }
}

pub(super) fn rule_text(g: &civil_engine::points::PointGroup) -> String {
    let mut t = format!("{}", g.include);
    if !g.exclude.is_empty() {
        t += &format!(", except {}", g.exclude);
    }
    t
}

/// Erase the drawn points on `layers`.
pub(super) fn erase_points(host: &mut dyn HostApi, layers: &[String]) {
    let l: Vec<&str> = layers.iter().map(String::as_str).collect();
    draw::erase_tagged(host, &l, &Tag::points());
}

/// Whether the project's points are drawn in this drawing (on any of their
/// possible layers with the project's description keys), in their `old`
/// state too: a deleted point's own layer must count, or deleting it would
/// skip the redraw that erases it.
pub(super) fn points_drawn(host: &dyn HostApi, p: &Project, old: &[civil_engine::points::CogoPoint]) -> bool {
    let store = p.points().unwrap_or_default();
    points_drawn_on(host, &draw::point_layers_changed(&p.desc_keys(), &store.points, old))
}

/// Whether any drawn point is on one of `layers`.
pub(super) fn points_drawn_on(host: &dyn HostApi, layers: &[String]) -> bool {
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if layers.iter().any(|l| l.eq_ignore_ascii_case(e.layer_name)) {
            handles.push(e.handle);
        }
    });
    let tag = Tag::points();
    handles.into_iter().any(|h| Tag::read(host, h).is_some_and(|t| t.kind == tag.kind))
}

/// `AT=x,y[,z];…` (drawing coordinates) as (northing, easting, z).
pub(super) fn point_picks(v: &str) -> Result<Vec<(Point, Option<f64>)>, String> {
    v.split(';')
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            let c: Vec<f64> = t.split(',').map(|x| x.trim().parse::<f64>().ok().filter(|x| x.is_finite())).collect::<Option<_>>().ok_or_else(|| format!("AT: '{t}' is not x,y[,z]"))?;
            match c[..] {
                [x, y] => Ok((Point::new(y, x), None)),
                [x, y, z] => Ok((Point::new(y, x), Some(z))),
                _ => Err(format!("AT: '{t}' is not x,y[,z]")),
            }
        })
        .collect()
}

/// `RD_POINTADD [Z=<elev>] [D=<description>] [N=<first number>]
/// [GROUP=<name>] [SURF=<surface>] [AT=x,y[,z];…]`: create points by
/// picking their locations, Enter to finish (Civil 3D's Create Points →
/// Manual). Numbers count up from N (past used ones), else after the
/// highest. The elevation is Z, or the surface's at that spot with SURF
/// (a spot off the surface is skipped, with a message), else the picked z
/// when it isn't 0, else none. `D` and `GROUP` take `_` for spaces; a new
/// group is made. `AT=` gives the locations instead of picking.
/// Bare, with a project open, [`PointAddDialog`] asks for the options
/// first and then picks the locations.
pub fn point_add(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(PointAddDialog::from_project(&p))));
            return Ok(());
        }
        let a = point_add_args(args)?;
        let p = project::current(host)?;
        let surface = a.surf.as_deref().map(|n| p.surface(n)).transpose()?;
        let Some(at) = a.at else {
            host.start_interactive(crate::commands::polished(Box::new(PickNewPoints { opts: opts_text(&a.opts), picks: Vec::new() })));
            return Ok(());
        };
        let picks = point_picks(&at)?;
        if picks.is_empty() {
            return Err("No points picked.".into());
        }
        let store = p.points()?;
        let mut new = Vec::new();
        for (pt, picked_z) in picks {
            let elevation = match (&surface, a.z) {
                (Some(s), _) => match s.tin.elevation_at(pt) {
                    Some(e) => Some(e),
                    None => {
                        host.push_output(&format!("  ({:.3}, {:.3}) is off surface '{}': no point there.", pt.e, pt.n, s.name));
                        continue;
                    }
                },
                (None, Some(z)) => Some(z),
                (None, None) => picked_z.filter(|z| *z != 0.0),
            };
            new.push(CogoPoint { number: 0, name: None, northing: pt.n, easting: pt.e, elevation, desc: a.desc.clone(), layer: None });
        }
        add_new_points(host, &p, store, new, a.from, a.group, "RD_POINTADD")
    });
}

/// `RD_POINTADD`'s options as the typed form reads them: names with `_`
/// read as a space, `AT` set aside, and `opts` as given without `AT`.
#[derive(Debug, Default, PartialEq)]
struct PointAddArgs {
    z: Option<f64>,
    desc: String,
    from: Option<u32>,
    group: Option<String>,
    surf: Option<String>,
    at: Option<String>,
    opts: Vec<(String, String)>,
}

fn point_add_args(args: &str) -> Result<PointAddArgs, String> {
    let (mut opts, _, rest) = split_args(args);
    if !rest.is_empty() {
        return Err(format!("'{rest}': write Z=, D=, N=, GROUP=, SURF= or AT= (spaces as _)"));
    }
    let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
    let mut a = PointAddArgs { at, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "Z" => a.z = Some(v.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("Z={v}: needs a number"))?),
            "D" => a.desc = v.replace('_', " "),
            "N" => a.from = Some(v.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("N={v}: needs a point number"))?),
            "GROUP" => a.group = Some(v.clone()),
            "SURF" => a.surf = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (Z, D, N, GROUP, SURF, AT)")),
        }
    }
    if a.z.is_some() && a.surf.is_some() {
        return Err("Give Z= or SURF=, not both.".into());
    }
    a.opts = opts;
    Ok(a)
}

/// Where [`PointAddDialog`] is: showing the dialog, picking locations after
/// OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_POINTADD` dialog: Z, D, N, GROUP and SURF, with the
/// project's surfaces shown. OK reads the line it would keep back through
/// the typed parser and checks the surface as it is now, then takes the
/// location clicks itself and dispatches the typed `AT=` form once at
/// Enter (a Dispatch may not lead into `start_interactive`, or the host's
/// Enter cancels the pick). Enter with no clicks changes nothing. A
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct PointAddDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    surfaces: Vec<String>,
    /// The chosen surface: 0 is none, else an index into `surfaces`.
    surface: usize,
    z: String,
    desc: String,
    n: String,
    group: String,
    /// The project's point groups, for the list.
    groups: Vec<String>,
    error: Option<String>,
    stage: AddStage,
    /// The typed line's options after OK, for the pick's dispatch.
    rest: String,
    picks: Vec<[f64; 3]>,
}

impl PointAddDialog {
    fn from_project(p: &Project) -> Self {
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            surfaces: p.surfaces().into_iter().map(|s| s.name).collect(),
            surface: 0,
            z: String::new(),
            desc: String::new(),
            n: String::new(),
            group: String::new(),
            groups: super::group_pick::names_in(p),
            error: None,
            stage: AddStage::Form,
            rest: String::new(),
            picks: Vec::new(),
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: Pick on Screen").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not added: {e}"), align_h: None });
        }
        let options = std::iter::once("(none)".to_string()).chain(self.surfaces.iter().cloned()).collect();
        d.with_control(DialogControl::InfoText {
            text: "After Pick Locations, click each point's location, then Enter. With a surface chosen, each point takes its elevation there, and the elevation field stays blank.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "z".into(), label: "Elevation (m):".into(), default: self.z.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .with_control(super::group_pick::join_list(&self.groups, &self.group))
        .with_control(super::group_pick::join_name(&self.groups, &self.group))
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Elevation from surface:".into(), options, default_index: self.surface })
        .submit_label("Pick Locations")
    }

    /// Keep the submitted values, then the typed line without `AT` for them,
    /// or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("Z", "Elevation"), ("SURF", "Surface"), ("AT", "Location"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &self.groups, values, &mut self.group)?;
        for (id, field) in [("z", &mut self.z), ("desc", &mut self.desc), ("n", &mut self.n), ("group", &mut self.group)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index <= self.surfaces.len() {
                self.surface = *index;
            }
        }
        // Z and N are one word each on the typed line: a second would be read
        // as another argument.
        if self.z.split_whitespace().count() > 1 {
            return Err(format!("Z='{}': one value", self.z));
        }
        if self.n.split_whitespace().count() > 1 {
            return Err(format!("N='{}': one value", self.n));
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let store = self.project.points().unwrap_or_default();
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&store, &self.group)?);
        let surf = self.surface.checked_sub(1).map(|i| self.surfaces[i].clone());
        // A chosen surface goes as a token; the read-back below decides
        // whether a real _ would find another surface.
        let surf_token = surf.as_deref().map(|n| carried_token(n).ok_or_else(|| format!("'{n}': the typed line can't carry this surface's name in SURF="))).transpose()?;
        let mut words = Vec::new();
        if !self.z.is_empty() {
            words.push(format!("Z={}", self.z));
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if let Some(t) = &surf_token {
            words.push(format!("SURF={t}"));
        }
        let args = words.join(" ");
        let line = format!("RD_POINTADD {args}");
        // The typed form's own checks, on the line OK would keep.
        let a = point_add_args(&args)?;
        let z = (!self.z.is_empty()).then(|| self.z.parse::<f64>().ok()).flatten();
        let n = (!self.n.is_empty()).then(|| self.n.parse::<u32>().ok()).flatten();
        let group_ok = reads_group(&store, a.group.as_deref(), &self.group);
        // SURF= must find the chosen surface itself (a real _ reads its own,
        // unless another surface has that spelling).
        let resolves = |t: &str| self.project.surface(t).ok().map(|s| s.name);
        let surf_ok = match (a.surf.as_deref(), surf.as_deref()) {
            (None, None) => true,
            (Some(t), Some(n)) => resolves(t).as_deref() == Some(n),
            _ => false,
        };
        if a.z != z || a.desc != self.desc || a.from != n || !group_ok || !surf_ok {
            return Err("the typed line would read the values differently from the ones given".into());
        }
        // Then the surface, on the project as it is now.
        if let Some(name) = &surf {
            self.project.surface(name)?;
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointAddDialog {
    fn prompt(&self) -> String {
        match self.stage {
            AddStage::Form => match &self.error {
                Some(e) => format!("RD_POINTADD  {e}. Fix the values:"),
                None => "RD_POINTADD  Add points:".into(),
            },
            AddStage::Pick => new_point_prompt(self.picks.len()),
            AddStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.stage == AddStage::Pick {
            pick_or_take_back(&mut self.picks, pt);
        }
        CommandStep::NeedPoint
    }
    /// The locations clicked so far (they are added at Enter).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.picks, pt)
    }
    /// Enter keeps the dialog while it is open, adds the picked locations
    /// once in the pick, and just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            AddStage::Form => CommandStep::NeedPoint,
            AddStage::Done => CommandStep::Done,
            AddStage::Pick if self.picks.is_empty() => CommandStep::Cancel,
            AddStage::Pick => {
                self.stage = AddStage::Done;
                let at: Vec<String> = self.picks.iter().map(|p| format!("{},{},{}", p[0], p[1], p[2])).collect();
                CommandStep::Dispatch(format!("RD_POINTADD AT={} {}", at.join(";"), self.rest).trim().to_owned())
            }
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == AddStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = AddStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                // Keep the line and pick the locations here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.rest = line.strip_prefix("RD_POINTADD ").unwrap_or_default().to_owned();
                self.error = None;
                self.stage = AddStage::Pick;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Number new points from `from` (past used numbers), else from the
/// project's next number (`RD_POINTNEXT`), else after the highest, add them
/// (to `group`, made if new), save, hint at surfaces to rebuild, redraw,
/// all in one undo group. A set next number moves past the points added
/// here; `from` (an explicit `N=`) leaves it alone.
pub(super) fn add_new_points(
    host: &mut dyn HostApi,
    p: &Project,
    mut store: civil_engine::points::PointStore,
    mut new: Vec<civil_engine::points::CogoPoint>,
    from: Option<u32>,
    group: Option<String>,
    cmd: &str,
) -> Result<(), String> {
    if new.is_empty() {
        return Err("No points added.".into());
    }
    // GROUP= is a typed name: it means an existing group as find_named
    // reads it, else it names the new group with its `_` read as a space.
    let group = group.map(|g| store.group(&g).map_or_else(|| g.replace('_', " "), |x| x.name.clone()));
    let numbered = from.is_none() && store.next_number.is_some();
    let free = store.free_numbers(from, new.len());
    for (pt, n) in new.iter_mut().zip(free) {
        pt.number = n;
    }
    let before = store.clone();
    let (numbers, _) = store.add(new, group.as_deref());
    if numbered {
        store.next_number = numbers.iter().max().and_then(|n| n.checked_add(1));
    }
    key_groups(host, p, &mut store, &numbers);
    p.commit_points(&store)?;
    host.push_undo(&undo_cmd(cmd));
    draw_points(host, p, &store, &before.points)?;
    after_points(host, p, &before, &store, &numbers, None);
    refresh_point_views(host, p, Some(&numbers), None);
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "Civil-OCS: added {} {}{} ({} in the project).",
        one_or(numbers.len(), "point", "points"),
        civil_engine::points::describe_numbers(&numbers),
        group.map(|g| format!(" to group '{g}'")).unwrap_or_default(),
        store.points.len()
    ));
    Ok(())
}

/// `RD_POINTALIGN [alignment] (GEOM | EVERY=<m> | DIVIDE=<n> | AT=<sta>[,…])
/// [OFFSET=<m>[,<m>…]] [D=<desc>] [GROUP=<name>] [N=<first>]
/// [SURF=<surface> | PROFILE=<profile>]`: COGO points along an alignment
/// (Civil 3D's Points → Alignment): at the geometry points, every m (the
/// start, multiples of the distance, the end), at n equal parts, or at the
/// listed stations; one per station per offset (right +, L/R prefixes).
/// The elevation is the surface's at the point, or the profile's at the
/// station (offsets take the centreline's profile elevation), else none.
/// Numbered, grouped and drawn as RD_POINTADD.
/// Bare, with a project open, [`PointAlignDialog`] asks for the arguments;
/// with no alignments it says so.
pub fn point_align(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointAlignDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let (opts, hex, rest) = split_args(args);
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let geom = words.iter().position(|w| w.eq_ignore_ascii_case("GEOM")).map(|i| words.remove(i)).is_some();
        let rest = words.join(" ");
        if rest.is_empty() && hex.is_none() {
            project::current(host)?;
            let args = format!("{}{}", if geom { "GEOM " } else { "" }, opts_text(&opts)).trim().to_owned();
            PickAlignment { command: "RD_POINTALIGN", args }.start(host);
            return Ok(());
        }
        let name = match hex {
            Some(h) => picked_alignment(host, &h)?,
            None => rest,
        };
        let p = project::current(host)?;
        let a = load(host, &name)?;
        let name = a.name.clone().unwrap_or(name);
        let args = point_align_args(args)?;
        let plan = point_align_plan(&p, &a, &name, &args)?;
        let placed = crate::pointalign::place(&a, &plan.at, &args.offsets, args.desc.as_deref())?;
        let mut new = Vec::new();
        for q in placed {
            let elevation = match (&plan.surface, &plan.profile) {
                (Some(s), _) => match s.tin.elevation_at(q.at) {
                    Some(z) => Some(z),
                    None => {
                        host.push_output(&format!("  {} is off surface '{}': no point there.", q.desc, s.name));
                        continue;
                    }
                },
                (None, Some(pr)) => match pr.elevation_at(q.internal) {
                    Some(z) => Some(z),
                    None => {
                        host.push_output(&format!("  {} is outside the profile '{}': no point there.", q.desc, args.prof.as_deref().unwrap_or("")));
                        continue;
                    }
                },
                (None, None) => None,
            };
            new.push(CogoPoint { number: 0, name: None, northing: q.at.n, easting: q.at.e, elevation, desc: q.desc, layer: None });
        }
        let store = p.points()?;
        add_new_points(host, &p, store, new, args.from, args.group, "RD_POINTALIGN")
    });
}

/// Where `RD_POINTALIGN` puts its points: GEOM, EVERY=<m>, DIVIDE=<n> or
/// AT=<stations>; every/DIVIDE/AT are checked against the alignment.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum AlignPlacement {
    Geom,
    Every(f64),
    Divide(usize),
    At(String),
}

/// `args` as `RD_POINTALIGN` reads them. Shared with [`PointAlignDialog`],
/// so its line reads as the typed form does.
#[derive(Debug)]
pub(super) struct PointAlignArgs {
    /// The alignment named on the line; empty when `hex` picks it.
    pub align: String,
    pub hex: Option<String>,
    pub placement: AlignPlacement,
    /// One point per station per offset (right +); 0 when OFFSET is absent.
    pub offsets: Vec<f64>,
    pub desc: Option<String>,
    pub group: Option<String>,
    pub from: Option<u32>,
    pub surf: Option<String>,
    pub prof: Option<String>,
}

fn point_align_args(args: &str) -> Result<PointAlignArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let geom = words.iter().position(|w| w.eq_ignore_ascii_case("GEOM")).map(|i| words.remove(i)).is_some();
    let align = words.join(" ");
    let mut placement = geom.then_some(AlignPlacement::Geom);
    let mut offsets = None;
    let (mut desc, mut group, mut from, mut surf, mut prof) = (None, None, None, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "EVERY" | "DIVIDE" | "AT" => {
                if placement.is_some() {
                    return Err("Give one of GEOM, EVERY=, DIVIDE= or AT=".to_owned());
                }
                placement = Some(match k.as_str() {
                    "EVERY" => AlignPlacement::Every(v.parse().map_err(|_| format!("EVERY={v}: needs a distance"))?),
                    "DIVIDE" => AlignPlacement::Divide(v.parse().map_err(|_| format!("DIVIDE={v}: needs a whole number"))?),
                    _ => AlignPlacement::At(v.clone()),
                });
            }
            "OFFSET" => {
                let list: Vec<f64> = v
                    .split(',')
                    .filter(|t| !t.is_empty())
                    .map(|t| parse_side_offset(t).ok_or_else(|| format!("OFFSET={v}: '{t}' is not an offset (5, -5, L5, R5)")))
                    .collect::<Result<_, _>>()?;
                if list.is_empty() {
                    return Err(format!("OFFSET={v}: needs one or more offsets"));
                }
                offsets = Some(list);
            }
            "D" => desc = Some(v.replace('_', " ")),
            "GROUP" => group = Some(v.clone()),
            "N" => from = Some(v.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("N={v}: needs a point number"))?),
            "SURF" => surf = Some(v.clone()),
            "PROFILE" => prof = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (EVERY, DIVIDE, AT, OFFSET, D, GROUP, N, SURF, PROFILE; or GEOM)")),
        }
    }
    let placement = placement.ok_or("Give GEOM, EVERY=<m>, DIVIDE=<n> or AT=<station>[,…]")?;
    if surf.is_some() && prof.is_some() {
        return Err("Give SURF= or PROFILE=, not both.".into());
    }
    if align.is_empty() && hex.is_none() {
        return Err("Give the alignment name.".into());
    }
    Ok(PointAlignArgs { align, hex, placement, offsets: offsets.unwrap_or_else(|| vec![0.0]), desc, group, from, surf, prof })
}

/// What `RD_POINTALIGN` places: the stations along `a` (stored as `name`),
/// and the elevation source, both checked on `p`.
pub(super) struct PointAlignPlan {
    pub at: Vec<crate::pointalign::At>,
    pub surface: Option<civil_engine::surface::SurfaceData>,
    pub profile: Option<civil_engine::profile::Profile>,
}

fn point_align_plan(p: &Project, a: &Alignment, name: &str, args: &PointAlignArgs) -> Result<PointAlignPlan, String> {
    let at = match &args.placement {
        AlignPlacement::Geom => crate::pointalign::geometry(a),
        AlignPlacement::Every(m) => crate::pointalign::every(a, *m)?,
        AlignPlacement::Divide(n) => crate::pointalign::divide(a, *n)?,
        AlignPlacement::At(text) => crate::pointalign::at_list(a, text)?,
    };
    let surface = args.surf.as_deref().map(|n| p.surface(n)).transpose()?;
    let profile = match &args.prof {
        Some(pn) => {
            // The dialog carries a profile's name with `_` for its spaces
            // (`PROFILE=EG_Profile`), read back as every other name is.
            let mut all = p.profiles(name);
            let names: Vec<&str> = all.iter().map(|q| q.name.as_str()).collect();
            let at = civil_engine::names::find_named(&names, pn).ok_or_else(|| format!("'{name}' has no profile '{}'", pn.replace('_', " ")))?;
            Some(all.swap_remove(at).profile().map_err(|e| e.to_string())?)
        }
        None => None,
    };
    Ok(PointAlignPlan { at, surface, profile })
}

/// The placement choices of [`PointAlignDialog`], in its field's order.
const ALIGN_PLACEMENT: [&str; 4] = ["At the geometry points", "Every (distance)", "Divide in equal parts", "At stations"];

/// One row of [`PointAlignDialog`]'s `Elevation from` list: no elevation, a
/// surface of the project, or a profile of one of its alignments.
#[derive(Clone, Debug, PartialEq)]
enum ElevSource {
    None,
    Surface(String),
    Profile { align: String, name: String },
}

impl ElevSource {
    /// The row as the list shows it. A profile names its alignment when
    /// the project has more than one (`several`): the list is filled when
    /// the dialog opens, before the alignment is chosen.
    fn label(&self, several: bool) -> String {
        match self {
            ElevSource::None => "None".into(),
            ElevSource::Surface(n) => format!("Surface: {n}"),
            ElevSource::Profile { align, name } if several => format!("Profile: {name} (of {align})"),
            ElevSource::Profile { name, .. } => format!("Profile: {name}"),
        }
    }
}

/// Why `RD_POINTALIGN`'s line can't carry `name` as its alignment: a word
/// with `=` reads as an option, a word starting with `#` as a pick, and
/// `GEOM` is taken out; spaces must be plain single ones (the rest of the
/// line is words joined by one space).
fn align_name_refusal(name: &str) -> Option<String> {
    let bad = name.split_whitespace().any(|w| {
        w.starts_with('#')
            || w.eq_ignore_ascii_case("GEOM")
            || w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()))
    });
    if bad || name.split_whitespace().collect::<Vec<_>>().join(" ") != name {
        return Some(format!("the typed line can't name '{name}' (it reads as a pick, an option or GEOM); rename it first"));
    }
    None
}

/// The bare `RD_POINTALIGN` dialog: the alignment, the placement and its
/// one value, OFFSET, D, GROUP and N, and the elevation source: one list of
/// the project's surfaces and every alignment's profiles. A dialog doesn't
/// refill on a change of alignment, so a profile of another alignment than
/// the chosen one is refused when OK is pressed. OK checks the line as the
/// typed form would (it is parsed again, and its alignment, placement,
/// names and values checked as they are now) and dispatches it; a refusal
/// reopens the dialog with the message and the values as given. Cancel
/// changes nothing.
struct PointAlignDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's named alignments, sorted as it stores them.
    aligns: Vec<String>,
    /// The chosen alignment: an index into `aligns`.
    align: usize,
    /// The chosen placement: 0 GEOM, 1 EVERY, 2 DIVIDE, 3 AT
    /// (`ALIGN_PLACEMENT`).
    placement: usize,
    /// The placement's value: a distance, a number of parts, or stations.
    value: String,
    offset: String,
    desc: String,
    group: String,
    /// The project's point groups, for the list.
    groups: Vec<String>,
    n: String,
    /// The `Elevation from` list, `None` first, then the surfaces, then
    /// each alignment's profiles.
    sources: Vec<ElevSource>,
    /// Every source of the project (`None`, the surfaces, every
    /// alignment's profiles): what `sources` is narrowed from.
    all: Vec<ElevSource>,
    /// The chosen elevation source: an index into `sources`.
    elev: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointAlignDialog {
    fn new(p: &Project, aligns: Vec<String>) -> Self {
        let mut sources = vec![ElevSource::None];
        sources.extend(p.surfaces().into_iter().map(|s| ElevSource::Surface(s.name)));
        for a in &aligns {
            sources.extend(p.profiles(a).into_iter().map(|q| ElevSource::Profile { align: a.clone(), name: q.name }));
        }
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            aligns,
            align: 0,
            placement: 0,
            value: String::new(),
            offset: String::new(),
            desc: String::new(),
            group: String::new(),
            groups: super::group_pick::names_in(p),
            n: String::new(),
            sources: Vec::new(),
            all: sources,
            elev: 0,
            error: None,
            closed: false,
        }
        .relisted()
    }

    /// Hunt (pattern 1): the `Elevation from` list holds the chosen
    /// alignment's profiles only (with the surfaces). It listed every
    /// alignment's, and one of another alignment was refused on OK. The
    /// chosen source stays chosen: a surface as it is, a profile when the
    /// alignment now chosen has one of that name, else `None`.
    fn relist(&mut self) {
        let chosen = self.sources.get(self.elev).cloned();
        let on = self.aligns.get(self.align).cloned().unwrap_or_default();
        self.sources = self.all.iter().filter(|s| !matches!(s, ElevSource::Profile { align, .. } if *align != on)).cloned().collect();
        self.elev = match chosen {
            Some(ElevSource::Profile { name, .. }) => self.sources.iter().position(|s| matches!(s, ElevSource::Profile { name: n, .. } if *n == name)),
            Some(other) => self.sources.iter().position(|s| *s == other),
            None => None,
        }
        .unwrap_or(0);
    }

    fn relisted(mut self) -> Self {
        self.relist();
        self
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        (!aligns.is_empty()).then(|| Self::new(p, aligns))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: Along Alignment").width(540.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Points along the alignment, one per station per offset. With a surface or a profile chosen, each takes its elevation there.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "align".into(), label: "Alignment:".into(), options: self.aligns.clone(), default_index: self.align })
        .with_control(DialogControl::Choice {
            id: "placement".into(),
            label: "Placement:".into(),
            options: ALIGN_PLACEMENT.iter().map(|s| s.to_string()).collect(),
            default_index: self.placement,
        })
        // One label for all placements: a dialog doesn't update while open.
        .with_control(DialogControl::Text {
            id: "value".into(),
            label: "Distance (m), number of parts, or stations:".into(),
            default: self.value.clone(),
        })
        .with_control(DialogControl::Text { id: "offset".into(), label: "Offsets (m, comma-separated; right +, left −):".into(), default: self.offset.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&self.groups, &self.group))
        .with_control(super::group_pick::join_name(&self.groups, &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .with_control(DialogControl::Choice {
            id: "elev".into(),
            label: "Elevation from:".into(),
            options: self.sources.iter().map(|s| s.label(self.aligns.len() > 1)).collect(),
            default_index: self.elev,
        })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("EVERY", "Distance"), ("DIVIDE", "Number of parts"), ("AT", "Stations"), ("OFFSET", "Offsets"), ("SURF", "Surface"), ("PROFILE", "Profile"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // Its refusal (a new group with no name yet) waits until every
        // field is kept (review B): a change of alignment redraws the
        // dialog from these, and must not lose what was typed.
        let joined = super::group_pick::join_read("group", &self.groups, values, &mut self.group);
        for (id, field) in [
            ("value", &mut self.value),
            ("offset", &mut self.offset),
            ("desc", &mut self.desc),
            ("group", &mut self.group),
            ("n", &mut self.n),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("align") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("placement") {
            if *index < ALIGN_PLACEMENT.len() {
                self.placement = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("elev") {
            if *index < self.sources.len() {
                self.elev = *index;
            }
        }
        joined?;
        // Each value is one word on the typed line: a second word would be
        // read as another argument. GEOM's value isn't written at all.
        let mut one_word = vec![("OFFSET", &self.offset), ("N", &self.n)];
        if self.placement != 0 {
            one_word.push((["EVERY", "DIVIDE", "AT"][self.placement.min(3) - 1], &self.value));
        }
        for (k, v) in one_word {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let store = self.project.points().unwrap_or_default();
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&store, &self.group)?);
        let name = self.aligns.get(self.align).cloned().unwrap_or_default();
        if name.is_empty() {
            return Err("Pick an alignment.".into());
        }
        if let Some(e) = align_name_refusal(&name) {
            return Err(e);
        }
        let mut words = vec![name.clone()];
        match self.placement {
            0 => words.push("GEOM".into()),
            1 => words.push(format!("EVERY={}", self.value)),
            2 => words.push(format!("DIVIDE={}", self.value)),
            _ => words.push(format!("AT={}", self.value)),
        }
        if !self.offset.is_empty() {
            words.push(format!("OFFSET={}", self.offset));
        }
        // The chosen source: 1 a surface, 2 a profile, with its name.
        let (elev, elev_name) = match self.sources.get(self.elev).cloned().unwrap_or(ElevSource::None) {
            ElevSource::None => (0, String::new()),
            ElevSource::Surface(n) => (1, n),
            ElevSource::Profile { align, name: profile } => {
                // The list was filled before the alignment was chosen.
                if align != name {
                    return Err(format!("Profile '{profile}' is a profile of '{align}', not of '{name}'. Choose one of {name}'s profiles, a surface, or None."));
                }
                (2, profile)
            }
        };
        match elev {
            1 => {
                let token = carried_token(&elev_name).ok_or_else(|| format!("'{elev_name}': this surface's name can't be used here (single spaces between words; no = or #); rename it first"))?;
                words.push(format!("SURF={token}"));
            }
            2 => {
                let token = carried_token(&elev_name).ok_or_else(|| format!("'{elev_name}': this profile's name can't be used here (single spaces between words; no = or #); rename it first"))?;
                words.push(format!("PROFILE={token}"));
            }
            _ => {}
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.join(" ");
        let line = format!("RD_POINTALIGN {args}");
        // The typed form's own checks, on the line OK would dispatch.
        let a = point_align_args(&args)?;
        // The line must read the chosen alignment and names back as given:
        // = and # read as options and picks, and GEOM is taken out.
        if a.hex.is_some() || a.align != name {
            return Err(format!("the typed line can't name '{name}' (it reads as a pick, an option or GEOM); rename it first"));
        }
        let given = |v: &String| (!v.is_empty()).then(|| v.clone());
        let group_ok = reads_group(&store, a.group.as_deref(), &self.group);
        // A name that resolves to nothing is left to the plan below, which
        // says which surface or profile is missing.
        let named_surface = |t: &str| self.project.surface(t).ok().map(|s| s.name);
        let named_profile = |t: &str| find_profile(&self.project, t, Some(&name)).ok().map(|pr| pr.name);
        let surf_ok = match (a.surf.as_deref(), (elev == 1).then_some(elev_name.as_str())) {
            (None, None) => true,
            (Some(t), Some(n)) => named_surface(t) == named_surface(n),
            _ => false,
        };
        let prof_ok = match (a.prof.as_deref(), (elev == 2).then_some(elev_name.as_str())) {
            (None, None) => true,
            (Some(t), Some(n)) => named_profile(t) == named_profile(n),
            _ => false,
        };
        if a.desc != given(&self.desc) || !group_ok || !surf_ok || !prof_ok {
            return Err("The description, the point group or the chosen surface or profile has a name this command would read as another (an underscore reads as a space). Rename it, or choose another.".into());
        }
        // Then its alignment, stations and elevation source, on the
        // project as it is now.
        let data = self.project.alignment(&name)?;
        let al = Alignment::new(&data).map_err(|e| e.to_string())?;
        let stored = al.name.clone().unwrap_or_else(|| name.clone());
        point_align_plan(&self.project, &al, &stored, &a)?;
        Ok(line)
    }
}

impl InteractiveCommand for PointAlignDialog {
    /// The elevation list follows the alignment chosen in the open
    /// dialog (see [`PointAlignDialog::relist`]); what was typed is kept.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["align"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        self.relist();
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTALIGN  {e}. Fix the values:"),
            None => "RD_POINTALIGN  Points along an alignment:".into(),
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

/// `RD_POINTSURF [surface] GRID=<dx>[,<dy>] [ANGLE=<deg>] [BOUND=<handle>]`
/// or `RD_POINTSURF [surface] POLY=<handle> [EVERY=<m>]`, plus `[D=<desc>]
/// [GROUP=<name>] [N=<first>]`: COGO points with the surface's elevation
/// (Civil 3D's Create Points → Surface). GRID covers the surface's extents,
/// or the closed polyline BOUND (edges included), dx apart along the grid's
/// x axis (ANGLE degrees counter-clockwise from east) and dy (default dx)
/// along its y axis; grid lines run through the area's south-west corner.
/// POLY puts one at each vertex of a polyline, plus with EVERY one at each
/// multiple of that distance from its start. Spots off the surface are
/// skipped and counted. With neither GRID nor POLY, pick the polyline (a
/// pick is POLY, or BOUND with GRID). Numbered, grouped and drawn as
/// RD_POINTADD.
/// Bare, with a project open, [`PointSurfDialog`] asks for the arguments;
/// with no surfaces it says so.
pub fn point_surf(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    use civil_engine::surface as surf;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointSurfDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = point_surf_args(args)?;
        // A pick fills POLY, or BOUND when gridding.
        let (bound, poly) = match &a.hex {
            Some(h) if a.grid.is_some() => (a.bound.clone().or_else(|| Some(h.clone())), a.poly.clone()),
            Some(h) => (a.bound.clone(), a.poly.clone().or_else(|| Some(h.clone()))),
            None => (a.bound.clone(), a.poly.clone()),
        };
        let p = project::current(host)?;
        let s = named_surface(&p, &a.surface)?;
        if s.tin.triangles.is_empty() {
            return Err(format!("Surface '{}' has no triangles. Rebuild it with RD_SURFREBUILD.", s.name));
        }
        if a.grid.is_none() && poly.is_none() {
            // No polyline on the line: pick one, and come back with it and
            // everything else (EVERY= included) as `#<handle>`.
            let mut line = s.name.replace(' ', "_");
            if let Some(e) = a.every {
                line.push_str(&format!(" EVERY={e}"));
            }
            if !a.desc.is_empty() {
                line.push_str(&format!(" D={}", a.desc.replace(' ', "_")));
            }
            if let Some(g) = &a.group {
                line.push_str(&format!(" GROUP={}", g.replace(' ', "_")));
            }
            if let Some(n) = a.from {
                line.push_str(&format!(" N={n}"));
            }
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_POINTSURF", args: line, prompt: "Select a polyline (a point at each vertex, and along it at the spacing given):" })));
            return Ok(());
        }
        let segments = |host: &mut dyn HostApi, hex: &str| -> Result<Vec<civil_engine::alignment::build::Segment>, String> {
            let hex = hex.trim_start_matches('#');
            let h = Handle::from(u64::from_str_radix(hex, 16).map_err(|_| format!("bad handle '{hex}'"))?);
            let e = host.entities_batch(&[h])?.into_iter().next().flatten().ok_or_else(|| format!("Object {hex} is not in the drawing."))?;
            match &e {
                EntityType::LwPolyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline(_) | EntityType::Polyline3D(_) | EntityType::Line(_) | EntityType::Arc(_) => {
                    draw::entity_segments(&e).filter(|s| !s.is_empty()).ok_or_else(|| format!("Object {hex} has no length."))
                }
                _ => Err(format!("Object {hex} is not a polyline, line or arc.")),
            }
        };
        let (pts, what) = match a.grid {
            Some((dx, dy)) => {
                let (region, clip) = match &bound {
                    Some(b) => {
                        let segs = segments(host, b)?;
                        let outline = draw::closed_outline(&segs, 0.01).ok_or_else(|| format!("BOUND {b}: the polyline is not closed (its ends are more than 1 mm apart)."))?;
                        (outline, true)
                    }
                    None => {
                        let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
                        for v in &s.tin.vertices {
                            lo = (lo.0.min(v[0]), lo.1.min(v[1]));
                            hi = (hi.0.max(v[0]), hi.1.max(v[1]));
                        }
                        (vec![Point::new(lo.0, lo.1), Point::new(lo.0, hi.1), Point::new(hi.0, hi.1), Point::new(hi.0, lo.1)], false)
                    }
                };
                let pts = surf::grid_points(&region, dx, dy, a.angle.unwrap_or(0.0), clip).map_err(|e| e.to_string())?;
                (pts, format!("{dx}{} grid", if dx == dy { String::new() } else { format!(" x {dy}") }))
            }
            None => {
                let h = poly.as_deref().expect("grid and polyline both absent: handled above");
                let segs = segments(host, h)?;
                let pts = surf::along_segments(&segs, a.every).map_err(|e| e.to_string())?;
                (pts, a.every.map(|e| format!("polyline vertices and every {e} m")).unwrap_or_else(|| "polyline vertices".into()))
            }
        };
        let (on, off) = surf::drape_points(&s.tin, &pts);
        if off > 0 {
            host.push_output(&format!("  {off} of {} from the {what} are off surface '{}': no points there.", plural(pts.len(), "spot"), s.name));
        }
        if on.is_empty() {
            return Err(format!("None of the {} from the {what} is on surface '{}'.", plural(pts.len(), "spot"), s.name));
        }
        let new = on.into_iter().map(|[n, e, z]| CogoPoint { number: 0, name: None, northing: n, easting: e, elevation: Some(z), desc: a.desc.clone(), layer: None }).collect();
        let store = p.points()?;
        add_new_points(host, &p, store, new, a.from, a.group, "RD_POINTSURF")
    });
}

/// `args` as `RD_POINTSURF` reads them. Shared with [`PointSurfDialog`], so
/// its line reads as the typed form does.
#[derive(Debug)]
struct PointSurfArgs {
    /// The surface named on the line; empty names the project's only one.
    surface: String,
    /// A `#hex` pick: fills POLY, or BOUND when gridding.
    hex: Option<String>,
    grid: Option<(f64, f64)>,
    /// ANGLE= as given: refused without GRID, even 0.
    angle: Option<f64>,
    bound: Option<String>,
    poly: Option<String>,
    every: Option<f64>,
    desc: String,
    group: Option<String>,
    from: Option<u32>,
}

fn point_surf_args(args: &str) -> Result<PointSurfArgs, String> {
    let usage = "RD_POINTSURF [surface] GRID=<dx>[,<dy>] [ANGLE=<deg>] [BOUND=<handle>] | POLY=<handle> [EVERY=<m>]; [D=] [GROUP=] [N=]";
    let (opts, hex, rest) = split_args(args);
    let (mut grid, mut angle, mut bound, mut poly, mut every, mut desc, mut group, mut from) = (None, None, None, None, None, String::new(), None, None);
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    for (k, v) in &opts {
        match k.as_str() {
            "GRID" => {
                let mut it = v.split(',');
                let dx = num("GRID", it.next().unwrap_or(""))?;
                let dy = match it.next() {
                    Some(t) => num("GRID", t)?,
                    None => dx,
                };
                if it.next().is_some() || dx <= 0.0 || dy <= 0.0 {
                    return Err(format!("GRID={v}: give <dx> or <dx>,<dy>, more than 0"));
                }
                grid = Some((dx, dy));
            }
            "ANGLE" => angle = Some(num("ANGLE", v)?),
            "BOUND" => bound = Some(v.clone()),
            "POLY" => poly = Some(v.clone()),
            "EVERY" => every = Some(num("EVERY", v)?).filter(|e| *e > 0.0).map(Some).ok_or_else(|| format!("EVERY={v}: needs a distance more than 0"))?,
            "D" => desc = v.replace('_', " "),
            "GROUP" => group = Some(v.clone()),
            "N" => from = Some(v.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("N={v}: needs a point number"))?),
            _ => return Err(format!("Unknown option '{k}'. {usage}")),
        }
    }
    // A pick fills POLY, or BOUND when gridding.
    if hex.is_some() {
        match grid {
            Some(_) if bound.is_none() => {}
            None if poly.is_none() => {}
            _ => return Err(format!("A picked object and {} both given.", if grid.is_some() { "BOUND=" } else { "POLY=" })),
        }
    }
    if grid.is_some() && poly.is_some() {
        return Err(format!("Give GRID= or POLY=, not both. {usage}"));
    }
    if grid.is_none() && (bound.is_some() || angle.is_some()) {
        return Err("BOUND= and ANGLE= go with GRID=.".into());
    }
    // EVERY= needs a polyline: POLY=, a `#hex` pick, or the pick the command
    // starts when neither GRID= nor POLY= is given.
    if grid.is_some() && every.is_some() {
        return Err("EVERY= goes with POLY=.".into());
    }
    Ok(PointSurfArgs { surface: rest, hex, grid, angle, bound, poly, every, desc, group, from })
}

/// The surface `RD_POINTSURF` names on its line.
fn named_surface(p: &Project, name: &str) -> Result<civil_engine::surface::SurfaceData, String> {
    p.surface(name)
}

/// The layout choices of [`PointSurfDialog`], in its field's order.
const SURF_LAYOUT: [&str; 2] = ["Grid over the surface", "Along a polyline (picked next)"];

/// Why `RD_POINTSURF`'s line can't carry `name` as its surface: a word with
/// `=` reads as an option, a word starting with `#` as a pick, and spaces
/// must be plain single ones (the rest of the line is words joined by one
/// space).
fn surf_name_refusal(name: &str) -> Option<String> {
    let bad = name.split_whitespace().any(|w| {
        w.starts_with('#') || w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()))
    });
    if bad || name.split_whitespace().collect::<Vec<_>>().join(" ") != name {
        return Some(format!("the typed line can't name '{name}' (it reads as a pick or an option); rename it first"));
    }
    None
}

/// Where [`PointSurfDialog`] is: showing the dialog, picking a polyline after
/// a POLY OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_POINTSURF` dialog: the surface, the layout (GRID or POLY)
/// and GRID's one value, ANGLE, EVERY, D, GROUP and N, with the project's
/// surfaces shown above them. OK reads its line back through the typed
/// parser; POLY then picks the polyline itself and dispatches once at the
/// end (a Dispatch may not lead into `start_interactive`, or the host's Enter
/// cancels the pick). GRID dispatches at OK. A refusal reopens the dialog
/// with the message and the values as given. Cancel changes nothing.
struct PointSurfDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's surfaces, as it stores them.
    surfaces: Vec<String>,
    /// The chosen surface: an index into `surfaces`.
    surface: usize,
    /// The chosen layout: 0 GRID, 1 POLY (`SURF_LAYOUT`).
    layout: usize,
    /// GRID's spacing `dx[,dy]`; POLY ignores it.
    value: String,
    angle: String,
    every: String,
    desc: String,
    group: String,
    /// The project's point groups, for the list.
    groups: Vec<String>,
    n: String,
    error: Option<String>,
    /// Where the dialog is: form, pick after a POLY OK, or dispatched.
    stage: SurfStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
}

impl PointSurfDialog {
    fn new(p: &Project, surfaces: Vec<String>) -> Self {
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            surfaces,
            surface: 0,
            layout: 0,
            value: String::new(),
            angle: String::new(),
            every: String::new(),
            desc: String::new(),
            group: String::new(),
            groups: super::group_pick::names_in(p),
            n: String::new(),
            error: None,
            stage: SurfStage::Form,
            rest: String::new(),
        }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(p, surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: From Surface").width(540.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Points on the surface at its elevation: on a grid over it, or along a polyline picked next.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice {
            id: "layout".into(),
            label: "Layout:".into(),
            options: SURF_LAYOUT.iter().map(|s| s.to_string()).collect(),
            default_index: self.layout,
        })
        // One label for both layouts: a dialog doesn't update while open.
        .with_control(DialogControl::Text { id: "value".into(), label: "Grid spacing (m: dx or dx,dy):".into(), default: self.value.clone() })
        .with_control(DialogControl::Text { id: "angle".into(), label: "Grid angle (degrees):".into(), default: self.angle.clone() })
        .with_control(DialogControl::Text { id: "every".into(), label: "Along the polyline, also every (m):".into(), default: self.every.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&self.groups, &self.group))
        .with_control(super::group_pick::join_name(&self.groups, &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GRID", "Grid spacing"), ("ANGLE", "Grid angle"), ("EVERY", "Distance along the polyline"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &self.groups, values, &mut self.group)?;
        for (id, field) in [
            ("value", &mut self.value),
            ("angle", &mut self.angle),
            ("every", &mut self.every),
            ("desc", &mut self.desc),
            ("group", &mut self.group),
            ("n", &mut self.n),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("layout") {
            if *index < SURF_LAYOUT.len() {
                self.layout = *index;
            }
        }
        // Each value is one word on the typed line: a second word would be
        // read as another argument. GRID ignores EVERY, POLY the spacing.
        let mut one_word = vec![("N", &self.n)];
        if self.layout == 0 {
            one_word.push(("GRID", &self.value));
            if !self.angle.is_empty() {
                one_word.push(("ANGLE", &self.angle));
            }
        } else if !self.every.is_empty() {
            one_word.push(("EVERY", &self.every));
        }
        for (k, v) in one_word {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let store = self.project.points().unwrap_or_default();
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&store, &self.group)?);
        let name = self.surfaces.get(self.surface).cloned().unwrap_or_default();
        if name.is_empty() {
            return Err("Pick a surface.".into());
        }
        if let Some(e) = surf_name_refusal(&name) {
            return Err(e);
        }
        let mut words = vec![name.clone()];
        if self.layout == 0 {
            words.push(format!("GRID={}", self.value));
            if !self.angle.is_empty() {
                words.push(format!("ANGLE={}", self.angle));
            }
        } else if !self.every.is_empty() {
            // No POLY=: the command asks for the polyline to be picked.
            words.push(format!("EVERY={}", self.every));
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.join(" ");
        let line = format!("RD_POINTSURF {args}");
        // The typed form's own checks, on the line OK would dispatch.
        let a = point_surf_args(&args)?;
        // The line must read the chosen surface and names back as given:
        // = and # read as options and picks.
        if a.hex.is_some() || a.surface != name {
            return Err(format!("the typed line can't name '{name}' (it reads as a pick or an option); rename it first"));
        }
        let group_ok = reads_group(&store, a.group.as_deref(), &self.group);
        if a.desc != self.desc || !group_ok {
            return Err("the typed line would read a description or group differently from the values given.".into());
        }
        let shown = match self.layout {
            0 => a.grid.is_some() && a.poly.is_none() && a.bound.is_none() && a.every.is_none() && a.angle.is_some() == !self.angle.is_empty(),
            _ => a.grid.is_none() && a.poly.is_none() && a.bound.is_none() && a.angle.is_none() && a.every.is_some() == !self.every.is_empty(),
        };
        if !shown {
            return Err("the typed line would not read the values given.".into());
        }
        // Then its surface, on the project as it is now.
        let s = named_surface(&self.project, &name)?;
        if s.tin.triangles.is_empty() {
            return Err(format!("Surface '{}' has no triangles. Rebuild it with RD_SURFREBUILD.", s.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointSurfDialog {
    fn prompt(&self) -> String {
        match self.stage {
            SurfStage::Form => match &self.error {
                Some(e) => format!("RD_POINTSURF  {e}. Fix the values:"),
                None => "RD_POINTSURF  Points from a surface:".into(),
            },
            SurfStage::Pick => "RD_POINTSURF  Select a polyline (a point at each vertex, and along it at the spacing given):".into(),
            SurfStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// POLY picks one entity, then the line dispatches, as the typed form's
    /// pick does.
    fn needs_object_pick(&self) -> bool {
        self.stage == SurfStage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != SurfStage::Pick {
            return CommandStep::Cancel;
        }
        self.stage = SurfStage::Done;
        CommandStep::Dispatch(format!("RD_POINTSURF {} #{:X}", self.rest, u64::from(handle)))
    }
    /// Enter keeps the dialog while it is open. After a POLY OK it cancels,
    /// as the typed form's pick does, and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            SurfStage::Form => CommandStep::NeedPoint,
            SurfStage::Pick => CommandStep::Cancel,
            SurfStage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == SurfStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = SurfStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) if self.layout == 1 => {
                // Keep the line and pick the polyline here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.rest = line.strip_prefix("RD_POINTSURF ").unwrap().to_owned();
                self.error = None;
                self.stage = SurfStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(line) => {
                self.stage = SurfStage::Done;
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

/// `D=`, `GROUP=` and `N=` of the Create Points commands, and the rest.
struct NewPointOpts {
    desc: String,
    group: Option<String>,
    from: Option<u32>,
    other: Vec<(String, String)>,
}

/// Split off `D=`, `GROUP=` and `N=`; anything else goes in `other`.
fn new_point_opts(opts: &[(String, String)]) -> Result<NewPointOpts, String> {
    let (mut desc, mut group, mut from, mut other) = (String::new(), None, None, Vec::new());
    for (k, v) in opts {
        match k.as_str() {
            "D" => desc = v.replace('_', " "),
            "GROUP" => group = Some(v.clone()),
            "N" => from = Some(v.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("N={v}: needs a point number"))?),
            _ => other.push((k.clone(), v.clone())),
        }
    }
    Ok(NewPointOpts { desc, group, from, other })
}

/// A point number from the project's points.
fn existing_point<'a>(store: &'a civil_engine::points::PointStore, tok: &str) -> Result<&'a civil_engine::points::CogoPoint, String> {
    let n = tok.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("'{tok}' is not a point number"))?;
    store.get(n).ok_or_else(|| format!("There is no point {n}."))
}

pub(super) const INTERP_USAGE: &str = "RD_POINTINTERP <p1> <p2> COUNT=<n> | EVERY=<m>; [OFFSET=<m>] [D=] [GROUP=] [N=]";

/// `args` as `RD_POINTINTERP` reads them. Shared with [`InterpDialog`], so
/// its line reads as the typed form does.
pub(super) struct InterpArgs {
    pub p1: String,
    pub p2: String,
    pub spacing: civil_engine::points::Spacing,
    pub offset: f64,
    pub desc: String,
    pub group: Option<String>,
    pub from: Option<u32>,
}

fn interp_args(args: &str) -> Result<InterpArgs, String> {
    use civil_engine::points::Spacing;
    let (opts, _, rest) = split_args(args);
    let NewPointOpts { desc, group, from, other: opts } = new_point_opts(&opts)?;
    let words: Vec<&str> = rest.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let [p1, p2] = words[..] else {
        return Err(format!("Give two point numbers. {INTERP_USAGE}"));
    };
    let (mut spacing, mut offset) = (None, 0.0);
    for (k, v) in &opts {
        let s = match k.as_str() {
            "COUNT" => Spacing::Count(v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("COUNT={v}: needs a whole number more than 0"))?),
            "EVERY" => Spacing::Every(v.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(|| format!("EVERY={v}: needs a distance more than 0"))?),
            "OFFSET" => {
                offset = parse_side_offset(v).ok_or_else(|| format!("OFFSET={v}: not an offset (5, -5, L5, R5)"))?;
                continue;
            }
            _ => return Err(format!("Unknown option '{k}'. {INTERP_USAGE}")),
        };
        if spacing.replace(s).is_some() {
            return Err(format!("Give COUNT= or EVERY=, not both. {INTERP_USAGE}"));
        }
    }
    let spacing = spacing.ok_or_else(|| format!("Give COUNT=<n> or EVERY=<m>. {INTERP_USAGE}"))?;
    Ok(InterpArgs { p1: p1.to_string(), p2: p2.to_string(), spacing, offset, desc, group, from })
}

/// The points [`interp_spots`] places, and the endpoint (if any) without an
/// elevation.
type InterpSpots = (Vec<(civil_engine::Point, Option<f64>)>, Option<u32>);

/// The points `a` places in `store`, and the endpoint (if any) without an
/// elevation: what both forms do once the line is read.
fn interp_spots(store: &civil_engine::points::PointStore, a: &InterpArgs) -> Result<InterpSpots, String> {
    let (pa, pb) = (existing_point(store, &a.p1)?, existing_point(store, &a.p2)?);
    let spots = civil_engine::points::interpolate(pa, pb, a.spacing, a.offset).map_err(|e| e.to_string())?;
    if spots.is_empty() {
        return Err(format!("Points {} and {} are {:.3} m apart: EVERY= is too long for any point between.", pa.number, pb.number, pa.point().distance(pb.point())));
    }
    let no_z = pa.elevation.is_none().then_some(pa.number).or_else(|| pb.elevation.is_none().then_some(pb.number));
    Ok((spots, no_z))
}

/// `RD_POINTINTERP <p1> <p2> (COUNT=<n> | EVERY=<m>) [OFFSET=<m>]
/// [D=<desc>] [GROUP=<name>] [N=<first>]`: points between two existing
/// points (Civil 3D's Create Points → Interpolate): n evenly spaced, or
/// one at each multiple of m from p1 (none on p2 itself). OFFSET moves
/// them to the side (right of p1→p2 +, or L/R). The elevation is linear
/// between the two points' elevations, or none when either has none.
/// Numbered, grouped and drawn as RD_POINTADD. Bare, with a project open,
/// [`InterpDialog`] asks for the arguments; with no points it says so.
pub fn point_interp(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match InterpDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let a = interp_args(args)?;
        let p = project::current(host)?;
        let store = p.points()?;
        let (spots, no_z) = interp_spots(&store, &a)?;
        if let Some(n) = no_z {
            host.push_output(&format!("  Point {n} has no elevation: the new points have none."));
        }
        let new = spots.into_iter().map(|(at, z)| CogoPoint { number: 0, name: None, northing: at.n, easting: at.e, elevation: z, desc: a.desc.clone(), layer: None }).collect();
        add_new_points(host, &p, store, new, a.from, a.group, "RD_POINTINTERP")
    });
}

/// The spacing choices of [`InterpDialog`], in its field's order.
const INTERP_SPACING: [&str; 2] = ["A number of points, evenly spaced", "Every (distance)"];

/// The bare `RD_POINTINTERP` dialog: the two points, the spacing and its
/// value, and the side offset, description, group and first number, with
/// the project's points shown above them. OK checks the line as the typed
/// form would (it is parsed again, and its points looked up as they are
/// now) and dispatches it; a refusal reopens the dialog with the message
/// and the values as given. Cancel changes nothing.
struct InterpDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    p1: String,
    p2: String,
    /// The chosen spacing: 0 COUNT, 1 EVERY (`INTERP_SPACING`).
    spacing: usize,
    /// The value for the chosen spacing.
    value: String,
    offset: String,
    desc: String,
    group: String,
    n: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl InterpDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self {
            store,
            p1: String::new(),
            p2: String::new(),
            spacing: 0,
            value: String::new(),
            offset: String::new(),
            desc: String::new(),
            group: String::new(),
            n: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Interpolate Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Points on the line between two points, with elevations in proportion. By distance, they are measured from the first point and none lands on the second.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "p1".into(), label: "From point number:".into(), default: self.p1.clone() })
        .with_control(DialogControl::Text { id: "p2".into(), label: "To point number:".into(), default: self.p2.clone() })
        .with_control(DialogControl::Choice { id: "spacing".into(), label: "Spacing:".into(), options: INTERP_SPACING.iter().map(|s| s.to_string()).collect(), default_index: self.spacing })
        .with_control(DialogControl::Text { id: "value".into(), label: "Number of points, or distance (m):".into(), default: self.value.clone() })
        .with_control(DialogControl::Text { id: "offset".into(), label: "Offset to the side (m; right +, or L5/R5):".into(), default: self.offset.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&super::group_pick::names(&self.store), &self.group))
        .with_control(super::group_pick::join_name(&super::group_pick::names(&self.store), &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("P1", "From point number"), ("P2", "To point number"), ("COUNT", "Number of points"), ("EVERY", "Distance"), ("OFFSET", "Offset to the side"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &super::group_pick::names(&self.store), values, &mut self.group)?;
        for (id, field) in [
            ("p1", &mut self.p1),
            ("p2", &mut self.p2),
            ("value", &mut self.value),
            ("offset", &mut self.offset),
            ("desc", &mut self.desc),
            ("group", &mut self.group),
            ("n", &mut self.n),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("spacing") {
            if *index < INTERP_SPACING.len() {
                self.spacing = *index;
            }
        }
        let key = if self.spacing == 0 { "COUNT" } else { "EVERY" };
        // Each of P1 and P2 is one point number: a comma or a second word
        // would be read as another point number on the typed line.
        for (k, v) in [("P1", &self.p1), ("P2", &self.p2)] {
            if v.split_whitespace().count() > 1 || v.contains(',') {
                return Err(format!("{k}='{v}': one point number"));
            }
        }
        // Each value is one word on the typed line: a second word would be
        // read as another point number.
        for (k, v) in [(key, &self.value), ("OFFSET", &self.offset), ("N", &self.n)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&self.store, &self.group)?);
        let mut words = vec![self.p1.clone(), self.p2.clone()];
        if !self.value.is_empty() {
            words.push(format!("{key}={}", self.value));
        }
        if !self.offset.is_empty() {
            words.push(format!("OFFSET={}", self.offset));
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.iter().filter(|w| !w.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        let line = format!("RD_POINTINTERP {args}").trim_end().to_owned();
        // The typed form's own checks, on the line OK would dispatch.
        let a = interp_args(&args)?;
        if a.desc != self.desc || !reads_group(&self.store, a.group.as_deref(), &self.group) {
            return Err("the typed line would read the description or group differently from the values given.".into());
        }
        // Then its look-ups and spacing, on the points as they are now.
        interp_spots(&self.store, &a)?;
        Ok(line)
    }
}

impl InteractiveCommand for InterpDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTINTERP  {e}. Fix the values:"),
            None => "RD_POINTINTERP  Points between two points:".into(),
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

pub(super) const POINTSLOPE_USAGE: &str = "RD_POINTSLOPE <p> TO=<x>,<y> | TO=<point> | DIR=<deg> DIST=<m>; SLOPE=<%|H:V> [EVERY=<m>] [D=] [GROUP=] [N=]";

/// `args` as `RD_POINTSLOPE` reads them. Shared with [`PointSlopeDialog`],
/// so its line reads as the typed form does.
pub(super) struct PointSlopeArgs {
    pub p: String,
    pub to: Option<String>,
    /// Azimuth in degrees, clockwise from north.
    pub dir: Option<f64>,
    pub dist: Option<f64>,
    /// Rise per metre.
    pub slope: f64,
    pub every: Option<f64>,
    pub desc: String,
    pub group: Option<String>,
    pub from: Option<u32>,
}

fn point_slope_args(args: &str) -> Result<PointSlopeArgs, String> {
    let (opts, _, rest) = split_args(args);
    let NewPointOpts { desc, group, from, other: opts } = new_point_opts(&opts)?;
    let (mut to, mut dir, mut dist, mut slope, mut every) = (None, None, None, None, None);
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    for (k, v) in &opts {
        match k.as_str() {
            "TO" => to = Some(v.clone()),
            "DIR" => dir = Some(num("DIR", v)?),
            "DIST" => dist = Some(num("DIST", v)?).filter(|d| *d > 0.0).map(Some).ok_or_else(|| format!("DIST={v}: needs a distance more than 0"))?,
            "SLOPE" => slope = Some(civil_engine::points::parse_slope(v).map_err(|e| e.to_string())?),
            "EVERY" => every = Some(num("EVERY", v)?).filter(|d| *d > 0.0).map(Some).ok_or_else(|| format!("EVERY={v}: needs a distance more than 0"))?,
            _ => return Err(format!("Unknown option '{k}'. {POINTSLOPE_USAGE}")),
        }
    }
    if rest.is_empty() || rest.contains(char::is_whitespace) {
        return Err(format!("Give one point number to start from. {POINTSLOPE_USAGE}"));
    }
    let slope = slope.ok_or_else(|| format!("Give SLOPE=. {POINTSLOPE_USAGE}"))?;
    Ok(PointSlopeArgs { p: rest.to_string(), to, dir, dist, slope, every, desc, group, from })
}

/// The points `a` places in `store`: what both forms do once the line is
/// read.
fn point_slope_spots(store: &civil_engine::points::PointStore, a: &PointSlopeArgs) -> Result<Vec<(Point, f64)>, String> {
    let start = existing_point(store, &a.p)?;
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    let (azimuth, dist) = match (&a.to, a.dir) {
        (Some(_), Some(_)) => return Err(format!("Give TO= or DIR=, not both. {POINTSLOPE_USAGE}")),
        (None, None) => return Err(format!("Give TO= or DIR=. {POINTSLOPE_USAGE}")),
        (None, Some(d)) => (d.to_radians(), a.dist.ok_or_else(|| format!("DIR= needs DIST=. {POINTSLOPE_USAGE}"))?),
        (Some(t), None) => {
            // Coordinates are x,y (easting first), as every typed point.
            let target = match t.contains([',', ':']) {
                true => typed_point("TO", t)?,
                false => existing_point(store, t).map_err(|e| format!("TO={t}: {e} Give a point number or <x>,<y>."))?.point(),
            };
            let (dn, de) = (target.n - start.northing, target.e - start.easting);
            let len = dn.hypot(de);
            if len < 0.001 {
                return Err(format!("TO={t} is at point {} itself: no direction.", start.number));
            }
            (de.atan2(dn), a.dist.unwrap_or(len))
        }
    };
    civil_engine::points::slope_points(start, azimuth, dist, a.slope, a.every).map_err(|e| e.to_string())
}

/// `RD_POINTSLOPE <p> (TO=<x>,<y> | TO=<point> | DIR=<deg>) [DIST=<m>]
/// SLOPE=<%|H:V> [EVERY=<m>] [D=<desc>] [GROUP=<name>] [N=<first>]`:
/// points out from an existing point at a slope (Civil 3D's Create Points
/// → Slope). TO gives the direction and, unless DIST is given, the
/// distance; DIR is an azimuth in degrees (clockwise from north) and needs
/// DIST. SLOPE is a grade in % (`-2`, `2%`) or H:V (`3:1`, `-3:1` down).
/// One point at the end, or with EVERY one at each multiple of it plus the
/// end; z = the point's elevation + slope × distance. Refused when the
/// point has no elevation. Numbered, grouped and drawn as RD_POINTADD.
/// Bare, with a project open, [`PointSlopeDialog`] asks for the arguments;
/// with no points it says so.
pub fn point_slope(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointSlopeDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let a = point_slope_args(args)?;
        let p = project::current(host)?;
        let store = p.points()?;
        let spots = point_slope_spots(&store, &a)?;
        let new = spots.into_iter().map(|(at, z)| CogoPoint { number: 0, name: None, northing: at.n, easting: at.e, elevation: Some(z), desc: a.desc.clone(), layer: None }).collect();
        add_new_points(host, &p, store, new, a.from, a.group, "RD_POINTSLOPE")
    });
}

/// The target choices of [`PointSlopeDialog`], in its field's order.
const SLOPE_TARGET: [&str; 3] = ["Toward coordinates x,y", "Toward a point", "Along an azimuth (deg)"];

/// The bare `RD_POINTSLOPE` dialog: the start point, the target and its
/// value, the distance, slope, spacing and the description, group and
/// first number, with the project's points shown above them. OK checks
/// the line as the typed form would (it is parsed again, and its points
/// looked up as they are now) and dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes
/// nothing.
struct PointSlopeDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    p: String,
    /// The chosen target: 0 TO coordinates, 1 TO point, 2 DIR
    /// (`SLOPE_TARGET`).
    target: usize,
    /// The target's value: `x,y`, a point number, or an azimuth.
    value: String,
    dist: String,
    slope: String,
    every: String,
    desc: String,
    group: String,
    n: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointSlopeDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self {
            store,
            p: String::new(),
            target: 0,
            value: String::new(),
            dist: String::new(),
            slope: String::new(),
            every: String::new(),
            desc: String::new(),
            group: String::new(),
            n: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: By Slope").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Points out from a point at a slope, toward a location or along an azimuth (clockwise from north; it needs a distance). The start point needs an elevation.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "p".into(), label: "From point number:".into(), default: self.p.clone() })
        .with_control(DialogControl::Choice {
            id: "target".into(),
            label: "Direction:".into(),
            options: SLOPE_TARGET.iter().map(|s| s.to_string()).collect(),
            default_index: self.target,
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Coordinates x,y, point number, or azimuth (deg):".into(), default: self.value.clone() })
        .with_control(DialogControl::Text { id: "dist".into(), label: "Distance (m; blank: as far as the target):".into(), default: self.dist.clone() })
        .with_control(DialogControl::Text { id: "slope".into(), label: "Slope (% or H:V, e.g. 2, -2%, 3:1):".into(), default: self.slope.clone() })
        .with_control(DialogControl::Text { id: "every".into(), label: "A point every (m; blank: the end only):".into(), default: self.every.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&super::group_pick::names(&self.store), &self.group))
        .with_control(super::group_pick::join_name(&super::group_pick::names(&self.store), &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("P", "From point number"), ("TO", "Direction"), ("DIR", "Azimuth"), ("DIST", "Distance"), ("SLOPE", "Slope"), ("EVERY", "A point every"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &super::group_pick::names(&self.store), values, &mut self.group)?;
        for (id, field) in [
            ("p", &mut self.p),
            ("value", &mut self.value),
            ("dist", &mut self.dist),
            ("slope", &mut self.slope),
            ("every", &mut self.every),
            ("desc", &mut self.desc),
            ("group", &mut self.group),
            ("n", &mut self.n),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("target") {
            if *index < SLOPE_TARGET.len() {
                self.target = *index;
            }
        }
        let key = if self.target == 2 { "DIR" } else { "TO" };
        // Each value is one word on the typed line: a second word would be
        // read as another argument.
        for (k, v) in [("P", &self.p), (key, &self.value), ("DIST", &self.dist), ("SLOPE", &self.slope), ("EVERY", &self.every), ("N", &self.n)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        // The typed form reads TO= by its comma: a coordinate needs one,
        // and a point number must not have one.
        match (self.target, self.value.as_str()) {
            (1, v) if v.contains(',') => return Err(format!("TO={v}: one point number")),
            (0, v) if !v.is_empty() && !v.contains(',') => return Err(format!("TO={v}: coordinates are x,y")),
            _ => {}
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&self.store, &self.group)?);
        let mut words = vec![self.p.clone()];
        if !self.value.is_empty() {
            words.push(format!("{key}={}", self.value));
        }
        if !self.dist.is_empty() {
            words.push(format!("DIST={}", self.dist));
        }
        if !self.slope.is_empty() {
            words.push(format!("SLOPE={}", self.slope));
        }
        if !self.every.is_empty() {
            words.push(format!("EVERY={}", self.every));
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.iter().filter(|w| !w.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        let line = format!("RD_POINTSLOPE {args}").trim_end().to_owned();
        // The typed form's own checks, on the line OK would dispatch.
        let a = point_slope_args(&args)?;
        if a.desc != self.desc || !reads_group(&self.store, a.group.as_deref(), &self.group) {
            return Err("the typed line would read the description or group differently from the values given.".into());
        }
        // Then its look-ups and slope, on the points as they are now.
        point_slope_spots(&self.store, &a)?;
        Ok(line)
    }
}

impl InteractiveCommand for PointSlopeDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTSLOPE  {e}. Fix the values:"),
            None => "RD_POINTSLOPE  Points out from a point at a slope:".into(),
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

/// Where an intersection leg starts: a point number or coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LegBase {
    Number(u32),
    At(Point),
}

/// The two legs of an `RD_POINTINT` option value: `<base>:<value>[:<off>]`
/// twice, comma-separated, where a base is a point number or `<x>,<y>` (easting first)
/// (so `1:45,2:120` and `1000,500:45:R2,7:90`). Offsets take L/R as
/// OFFSET= does.
pub(super) fn parse_int_legs(key: &str, v: &str) -> Result<[(LegBase, f64, f64); 2], String> {
    let bad = |why: &str| format!("{key}={v}: {why}. Each leg is <point>:<value>[:<offset>] or <x>,<y>:<value>[:<offset>].");
    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|x| x.is_finite());
    let mut legs = Vec::new();
    // A base typed as coordinates: its x (easting) comes first.
    let mut easting: Option<f64> = None;
    for tok in v.split(',') {
        let Some((head, tail)) = tok.split_once(':') else {
            if easting.is_some() {
                return Err(bad(&format!("'{tok}' has no :<value>")));
            }
            easting = Some(num(tok).ok_or_else(|| bad(&format!("'{tok}' is not a number")))?);
            continue;
        };
        let base = match easting.take() {
            Some(e) => LegBase::At(Point::new(num(head).ok_or_else(|| bad(&format!("y '{head}' is not a number")))?, e)),
            None => LegBase::Number(head.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| bad(&format!("'{head}' is not a point number")))?),
        };
        let (value, offset) = match tail.split_once(':') {
            Some((val, off)) => (val, parse_side_offset(off.trim()).ok_or_else(|| bad(&format!("offset '{off}' is not a number (2, -2, L2, R2)")))?),
            None => (tail, 0.0),
        };
        legs.push((base, num(value).ok_or_else(|| bad(&format!("'{value}' is not a number")))?, offset));
    }
    if easting.is_some() {
        return Err(bad("an x with no y"));
    }
    <[_; 2]>::try_from(legs).map_err(|l| bad(&format!("needs two legs, got {}", l.len())))
}

pub(super) const POINTINT_USAGE: &str = "RD_POINTINT DIRDIR=<p1>:<az1>,<p2>:<az2> | DISTDIST=<p1>:<r1>,<p2>:<r2> | DIRDIST=<p1>:<az>,<p2>:<r>; legs may end :<offset>; base = point or <x>,<y>; [PICK=NEAR:<x>,<y>|LEFT|RIGHT] [Z=] [D=] [GROUP=] [N=]";

/// `args` as `RD_POINTINT` reads them. Shared with [`PointIntDialog`], so
/// its line reads as the typed form does.
pub(super) struct PointIntArgs {
    /// `DIRDIR`, `DISTDIST` or `DIRDIST`.
    pub kind: String,
    pub legs: [(LegBase, f64, f64); 2],
    pub pick: civil_engine::points::IntPick,
    /// Elevation for the new points; none unless given.
    pub z: Option<f64>,
    pub desc: String,
    pub group: Option<String>,
    pub from: Option<u32>,
}

fn point_int_args(args: &str) -> Result<PointIntArgs, String> {
    use civil_engine::points::IntPick;
    let (opts, _, rest) = split_args(args);
    let NewPointOpts { desc, group, from, other: opts } = new_point_opts(&opts)?;
    if !rest.is_empty() {
        return Err(format!("Unexpected '{rest}'. {POINTINT_USAGE}"));
    }
    let (mut legs, mut pick, mut z) = (None, IntPick::Both, None);
    for (k, v) in &opts {
        match k.as_str() {
            "DIRDIR" | "DISTDIST" | "DIRDIST" => {
                if legs.replace((k.clone(), parse_int_legs(k, v)?)).is_some() {
                    return Err(format!("Give one of DIRDIR=, DISTDIST= or DIRDIST=. {POINTINT_USAGE}"));
                }
            }
            "PICK" => {
                let u = v.to_ascii_uppercase();
                pick = match u.as_str() {
                    "LEFT" | "L" => IntPick::Left,
                    "RIGHT" | "R" => IntPick::Right,
                    "BOTH" => IntPick::Both,
                    _ => {
                        // x,y, easting first, as every typed point.
                        let at = u.strip_prefix("NEAR:").and_then(|t| typed_point("PICK", t).ok());
                        IntPick::Near(at.ok_or_else(|| format!("PICK={v}: give NEAR:<x>,<y>, LEFT, RIGHT or BOTH"))?)
                    }
                }
            }
            "Z" => z = Some(v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("Z={v}: needs an elevation"))?),
            _ => return Err(format!("Unknown option '{k}'. {POINTINT_USAGE}")),
        }
    }
    let (kind, legs) = legs.ok_or_else(|| format!("Give DIRDIR=, DISTDIST= or DIRDIST=. {POINTINT_USAGE}"))?;
    Ok(PointIntArgs { kind, legs, pick, z, desc, group, from })
}

/// Where the legs of `a` meet in `store`: built from its points,
/// intersected, and the pick kept. Refused as the typed form refuses.
fn point_int_spots(store: &civil_engine::points::PointStore, a: &PointIntArgs) -> Result<Vec<Point>, String> {
    use civil_engine::points::{intersect, pick_intersections, IntLeg};
    let base = |b: LegBase| match b {
        LegBase::At(pt) => Ok(pt),
        LegBase::Number(n) => store.get(n).map(|c| c.point()).ok_or_else(|| format!("There is no point {n}.")),
    };
    let dir = |(b, az, off): (LegBase, f64, f64)| -> Result<IntLeg, String> { Ok(IntLeg::Dir { base: base(b)?, azimuth: az.to_radians(), offset: off }) };
    let dist = |(b, r, off): (LegBase, f64, f64)| -> Result<IntLeg, String> {
        if r <= 0.0 {
            return Err(format!("{}: a distance must be more than 0 (got {r}).", a.kind));
        }
        Ok(IntLeg::Dist { base: base(b)?, radius: r, offset: off })
    };
    let [l1, l2] = a.legs;
    let (left, right) = match a.kind.as_str() {
        "DIRDIR" => (dir(l1)?, dir(l2)?),
        "DISTDIST" => (dist(l1)?, dist(l2)?),
        _ => (dir(l1)?, dist(l2)?),
    };
    let sols = intersect(&left, &right).map_err(|e| e.to_string())?;
    if sols.is_empty() {
        return Err(format!("{}: the legs don't meet, so there's no intersection.", a.kind));
    }
    pick_intersections(sols, a.pick, left.base(), right.base()).map_err(|e| e.to_string())
}

/// `RD_POINTINT (DIRDIR=<p1>:<az1>,<p2>:<az2> | DISTDIST=<p1>:<r1>,<p2>:<r2>
/// | DIRDIST=<p1>:<az>,<p2>:<r>) [PICK=NEAR:<x>,<y>|LEFT|RIGHT] [Z=<elev>]
/// [D=] [GROUP=] [N=]`: points where two legs cross (Civil 3D's Create
/// Points → Intersections). A base is a point number or `<x>,<y>`; an
/// azimuth is degrees clockwise from north (as RD_POINTSLOPE). Each leg
/// may end in `:<offset>`: a direction line moves right (+, R) or left
/// (−, L), a distance adds to the radius. Two solutions: both by default;
/// PICK keeps the one nearest a point, or the one left/right of the line
/// from the first base to the second. No elevation unless Z= is given.
/// Bare, with a project open, [`PointIntDialog`] asks for the arguments;
/// with no points it says so.
pub fn point_int(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::{CogoPoint, IntPick};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointIntDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let a = point_int_args(args)?;
        let p = project::current(host)?;
        let store = p.points()?;
        let sols = point_int_spots(&store, &a)?;
        if sols.len() == 2 && a.pick == IntPick::Both {
            host.push_output("  Two solutions: adding both (PICK=NEAR:<x>,<y>, LEFT or RIGHT keeps one).");
        }
        let new = sols.into_iter().map(|at| CogoPoint { number: 0, name: None, northing: at.n, easting: at.e, elevation: a.z, desc: a.desc.clone(), layer: None }).collect();
        add_new_points(host, &p, store, new, a.from, a.group, "RD_POINTINT")
    });
}

/// New text (a description) as the typed line carries it: its spaces as
/// `_`, refused when it holds a real `_` (or other whitespace), which
/// would not come back as given.
fn carried_name(what: &str, v: &str) -> Result<String, String> {
    if v.contains('_') || v.chars().any(|c| c.is_whitespace() && c != ' ') {
        return Err(format!("{what}='{v}': can't hold an underscore (_), a tab or a line break"));
    }
    Ok(v.replace(' ', "_"))
}

/// A point group as the typed line carries it: a name the store has under
/// that exact spelling goes as it is (a real `_` kept, which find_named
/// reads back); a new group's `_` would read as a space, so it is refused.
/// A token that finds another group is refused by the caller's read-back.
fn carried_group(store: &civil_engine::points::PointStore, v: &str) -> Result<String, String> {
    if v.is_empty() {
        return Ok(String::new());
    }
    let Some(token) = carried_token(v) else {
        return Err(format!("GROUP='{v}': single spaces between words, and no = or #"));
    };
    if v.contains('_') && !store.group(v).is_some_and(|g| g.name == v) {
        return Err(format!("GROUP='{v}': a new group's name can't hold an underscore (_); name an existing group, or write a space"));
    }
    Ok(token)
}

/// Whether a typed `GROUP=` token (if any) is read as the group `name`, the
/// dialog's choice (empty for none), by the typed form's own lookup: an
/// existing group under its stored spelling, else a new group named with
/// the typed `_` read as a space.
fn reads_group(store: &civil_engine::points::PointStore, token: Option<&str>, name: &str) -> bool {
    match (token, name.is_empty()) {
        (None, true) => true,
        (Some(t), false) => store.group(t).map_or_else(|| t.replace('_', " ") == name, |g| g.name == name),
        _ => false,
    }
}

/// The method choices of [`PointIntDialog`], in its field's order: the
/// typed option name each pair of legs goes on the line under.
const INT_METHOD: [&str; 3] = ["DIRDIR", "DISTDIST", "DIRDIST"];

/// The method choices as the dialog words them, in [`INT_METHOD`]'s order.
const INT_METHOD_WORDS: [&str; 3] = ["Direction and direction", "Distance and distance", "Direction and distance"];

/// The pick choices of [`PointIntDialog`], in its field's order.
const INT_PICK: [&str; 4] = ["Both", "Left", "Right", "Near"];

/// The bare `RD_POINTINT` dialog: the method, one leg each, the pick and
/// its NEAR point, the elevation and the description, group and first
/// number, with the project's points shown above them. OK checks the line
/// as the typed form would (it is parsed again, and its points looked up
/// and intersected as they are now) and dispatches it; a refusal reopens
/// the dialog with the message and the values as given. Cancel changes
/// nothing.
struct PointIntDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    /// The chosen method: 0 DIRDIR, 1 DISTDIST, 2 DIRDIST (`INT_METHOD`).
    method: usize,
    /// The legs, each `<base>:<az or r>[:<offset>]` (a base is a point
    /// number or `<x>,<y>`).
    leg1: String,
    leg2: String,
    /// The chosen pick: 0 Both, 1 Left, 2 Right, 3 Near (`INT_PICK`).
    pick: usize,
    /// The NEAR point `<x>,<y>`: used with PICK Near.
    near: String,
    z: String,
    desc: String,
    group: String,
    n: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointIntDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self {
            store,
            method: 0,
            leg1: String::new(),
            leg2: String::new(),
            pick: 0,
            near: String::new(),
            z: String::new(),
            desc: String::new(),
            group: String::new(),
            n: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: At Intersections").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Points where two legs cross. A leg starts at a point number or x,y, then an azimuth (degrees clockwise from north) or a radius, and may end :offset (a direction moves right +, left −; a radius grows).".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "method".into(),
            label: "Method:".into(),
            options: INT_METHOD_WORDS.iter().map(|s| s.to_string()).collect(),
            default_index: self.method,
        })
        // One label for either leg type: a dialog doesn't update while open.
        .with_control(DialogControl::Text {
            id: "leg1".into(),
            label: "Leg 1 (start : azimuth or radius [: offset]):".into(),
            default: self.leg1.clone(),
        })
        .with_control(DialogControl::Text {
            id: "leg2".into(),
            label: "Leg 2 (start : azimuth or radius [: offset]):".into(),
            default: self.leg2.clone(),
        })
        .with_control(DialogControl::Choice {
            id: "pick".into(),
            label: "Crossings to keep:".into(),
            options: INT_PICK.iter().map(|s| s.to_string()).collect(),
            default_index: self.pick,
        })
        .with_control(DialogControl::Text { id: "near".into(), label: "Near location (x,y; with Near):".into(), default: self.near.clone() })
        .with_control(DialogControl::Text { id: "z".into(), label: "Elevation (m; blank: none):".into(), default: self.z.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&super::group_pick::names(&self.store), &self.group))
        .with_control(super::group_pick::join_name(&super::group_pick::names(&self.store), &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DIRDIR", "Legs"), ("DISTDIST", "Legs"), ("DIRDIST", "Legs"), ("Leg 1", "Leg 1"), ("Leg 2", "Leg 2"), ("PICK", "Crossings to keep"), ("NEAR", "Near location"), ("Z", "Elevation"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &super::group_pick::names(&self.store), values, &mut self.group)?;
        for (id, field) in [
            ("leg1", &mut self.leg1),
            ("leg2", &mut self.leg2),
            ("near", &mut self.near),
            ("z", &mut self.z),
            ("desc", &mut self.desc),
            ("group", &mut self.group),
            ("n", &mut self.n),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("method") {
            if *index < INT_METHOD.len() {
                self.method = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("pick") {
            if *index < INT_PICK.len() {
                self.pick = *index;
            }
        }
        // Each value is one word on the typed line: a second word would be
        // read as another argument.
        for (k, v) in [("Leg 1", &self.leg1), ("Leg 2", &self.leg2), ("NEAR", &self.near), ("Z", &self.z), ("N", &self.n)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        for (k, v) in [("Leg 1", &self.leg1), ("Leg 2", &self.leg2)] {
            if v.is_empty() {
                return Err(format!("Give both legs ({k} is blank)."));
            }
        }
        if self.pick == 3 && self.near.is_empty() {
            return Err("Near needs a location: x,y.".into());
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&self.store, &self.group)?);
        let method = INT_METHOD[self.method];
        let mut words = vec![format!("{method}={},{}", self.leg1, self.leg2)];
        match self.pick {
            1 => words.push("PICK=LEFT".into()),
            2 => words.push("PICK=RIGHT".into()),
            3 => words.push(format!("PICK=NEAR:{}", self.near)),
            _ => {}
        }
        if !self.z.is_empty() {
            words.push(format!("Z={}", self.z));
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.join(" ");
        let line = format!("RD_POINTINT {args}");
        // The typed form's own checks, on the line OK would dispatch.
        let a = point_int_args(&args)?;
        if a.desc != self.desc || !reads_group(&self.store, a.group.as_deref(), &self.group) {
            return Err("the typed line would read the description or group differently from the values given.".into());
        }
        if a.kind.as_str() != method {
            return Err("the typed line would read the method differently from the choice.".into());
        }
        // Then its look-ups, intersection and pick, on the points as they
        // are now.
        point_int_spots(&self.store, &a)?;
        Ok(line)
    }
}

impl InteractiveCommand for PointIntDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTINT  {e}. Fix the values:"),
            None => "RD_POINTINT  Intersection points:".into(),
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

/// `RD_POINTCORRIDOR [corridor] [CODES=<code>[,…] | CODES=*] [FROM=<sta>]
/// [TO=<sta>] [D=<desc>] [GROUP=<name>] [N=<first>]`: COGO points at the
/// corridor's placed assembly points (Civil 3D's Corridor Points): one per
/// section per point with one of the codes (assembly point names, any
/// case; * or none given = all), within the station range, at the point's
/// elevation. The description is the code unless D= is given. The corridor
/// is built as RD_CORRIDOR builds it. Numbered, grouped and drawn as
/// RD_POINTADD.
/// Bare, with a project open, [`PointCorridorDialog`] asks for the
/// arguments; with no corridors it says so.
pub fn point_corridor(host: &mut dyn HostApi, args: &str) {
    use civil_engine::points::CogoPoint;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointCorridorDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no corridors. Build one with RD_CORRIDOR.", p.name)),
            };
        }
        let a = point_corridor_args(args)?;
        let p = project::current(host)?;
        let c = named_corridor(&p, &a.name)?;
        let pts = corridor_code_points(&p, &c, &a)?;
        let new = pts
            .into_iter()
            .map(|q| CogoPoint { number: 0, name: None, northing: q.point.n, easting: q.point.e, elevation: Some(q.z), desc: if a.desc.is_empty() { q.code } else { a.desc.clone() }, layer: None })
            .collect();
        let store = p.points()?;
        add_new_points(host, &p, store, new, a.n, a.group, "RD_POINTCORRIDOR")
    });
}

/// `args` as `RD_POINTCORRIDOR` reads them. Shared with
/// [`PointCorridorDialog`], so its line reads as the typed form does.
#[derive(Debug, PartialEq)]
struct PointCorridorArgs {
    /// The corridor named on the line; empty names the project's only one.
    name: String,
    /// CODES= (None = every code, like `*` or no CODES=).
    codes: Option<Vec<String>>,
    /// FROM= and TO= as given (displayed stations).
    from: Option<f64>,
    to: Option<f64>,
    desc: String,
    group: Option<String>,
    /// N=.
    n: Option<u32>,
}

fn point_corridor_args(args: &str) -> Result<PointCorridorArgs, String> {
    let usage = "RD_POINTCORRIDOR [corridor] [CODES=<code>[,…]|*] [FROM=<sta>] [TO=<sta>] [D=] [GROUP=] [N=]";
    let (opts, _, name) = split_args(args);
    let NewPointOpts { desc, group, from: n, other: opts } = new_point_opts(&opts)?;
    let (mut codes, mut from, mut to) = (None, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "CODES" if v.trim() == "*" => codes = None,
            "CODES" => {
                let c: Vec<String> = v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                if c.is_empty() {
                    return Err(format!("CODES={v}: give codes, or * for all"));
                }
                codes = Some(c);
            }
            "FROM" => from = Some(parse_station(v)?),
            "TO" => to = Some(parse_station(v)?),
            _ => return Err(format!("Unknown option '{k}'. {usage}")),
        }
    }
    if let (Some(f), Some(t)) = (from, to) {
        if f > t {
            return Err(format!("FROM={f} is past TO={t}."));
        }
    }
    Ok(PointCorridorArgs { name, codes, from, to, desc, group, n })
}

/// The corridor `RD_POINTCORRIDOR`'s line names, resolved as `RD_CORRIDOR`'s
/// NAME= reads one ([`find_named`]: exact first, then case, then `_` as a
/// space), or the project's only one when the line names none.
fn named_corridor(p: &Project, name: &str) -> Result<civil_engine::corridor::CorridorData, String> {
    let list = p.corridors();
    match name.is_empty() {
        false => {
            let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
            match find_named(&names, name) {
                Some(i) => Ok(list.into_iter().nth(i).unwrap()),
                None => Err(format!("No corridor '{name}'")),
            }
        }
        true if list.len() == 1 => Ok(list.into_iter().next().unwrap()),
        true if list.is_empty() => Err("The project has no corridors. Build one with RD_CORRIDOR.".into()),
        true => Err(format!("Name the corridor: {}.", list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// The points `RD_POINTCORRIDOR` places: builds the corridor as the typed
/// command does, then takes the points with the arguments' codes and
/// stations. Shared with [`PointCorridorDialog`], which checks them as they
/// are now (an unknown code or an empty range reopens it).
fn corridor_code_points(p: &Project, c: &civil_engine::corridor::CorridorData, a: &PointCorridorArgs) -> Result<Vec<civil_engine::corridor::CodePoint>, String> {
    let align = Alignment::new(&p.alignment_stored(&c.alignment)?).map_err(|e| e.to_string())?;
    let surfaces = p.surfaces();
    let inp = corridor_inputs(p, c, &surfaces)?;
    let secs = inp.build(&align, c)?;
    civil_engine::corridor::corridor_points(&secs, a.codes.as_deref(), a.from, a.to).map_err(|e| format!("Corridor '{}': {e}.", c.name))
}

/// Why `RD_POINTCORRIDOR`'s line can't carry `name` as its corridor: a word
/// with `=` reads as an option and a word starting with `#` as a pick, and
/// spaces must be plain single ones (the rest of the line is words joined
/// by one space).
fn corridor_name_refusal(name: &str) -> Option<String> {
    let bad = name.split_whitespace().any(|w| {
        w.starts_with('#') || w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()))
    });
    if bad || name.split_whitespace().collect::<Vec<_>>().join(" ") != name {
        return Some(format!("the typed line can't name '{name}' (it reads as a pick or an option); rename it first"));
    }
    None
}

/// The bare `RD_POINTCORRIDOR` dialog: the corridor, CODES, FROM, TO, D,
/// GROUP and N, with the project's corridors shown above them. OK builds
/// the line, reads it back through the typed parser, checks the corridor
/// and its points as they are now (the unknown-code and station-range
/// refusals included), and dispatches it; a refusal reopens the dialog with
/// the message and the values as given. Cancel changes nothing.
struct PointCorridorDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's corridors, as it stores them.
    corridors: Vec<String>,
    /// The chosen corridor: an index into `corridors`.
    corridor: usize,
    /// CODES: blank or `*` is every code.
    codes: String,
    from: String,
    to: String,
    desc: String,
    group: String,
    /// The project's point groups, for the list.
    groups: Vec<String>,
    n: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointCorridorDialog {
    fn new(p: &Project, corridors: Vec<String>) -> Self {
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            corridors,
            corridor: 0,
            codes: String::new(),
            from: String::new(),
            to: String::new(),
            desc: String::new(),
            group: String::new(),
            groups: super::group_pick::names_in(p),
            n: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no corridors.
    fn from_project(p: &Project) -> Option<Self> {
        let corridors: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        (!corridors.is_empty()).then(|| Self::new(p, corridors))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Points: From Corridor").width(540.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "One point at each corridor point that has one of the codes, in every section, at its elevation. A blank description is the point's code.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "corridor".into(), label: "Corridor:".into(), options: self.corridors.clone(), default_index: self.corridor })
        .with_control(DialogControl::Text { id: "codes".into(), label: "Point codes (comma-separated; blank: all):".into(), default: self.codes.clone() })
        .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start):".into(), default: self.from.clone() })
        .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end):".into(), default: self.to.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(super::group_pick::join_list(&self.groups, &self.group))
        .with_control(super::group_pick::join_name(&self.groups, &self.group))
        .with_control(DialogControl::Text { id: "n".into(), label: "First point number:".into(), default: self.n.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("CODES", "Point codes"), ("FROM", "From station"), ("TO", "To station"), ("D", "Description"), ("GROUP", "Point group"), ("N", "First point number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        super::group_pick::join_read("group", &self.groups, values, &mut self.group)?;
        for (id, field) in [("codes", &mut self.codes), ("from", &mut self.from), ("to", &mut self.to), ("desc", &mut self.desc), ("group", &mut self.group), ("n", &mut self.n)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                self.corridor = *index;
            }
        }
        // Each value is one word on the typed line: a second word would be
        // read as another argument (or as part of the corridor's name).
        for (k, v) in [("CODES", &self.codes), ("FROM", &self.from), ("TO", &self.to), ("N", &self.n)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one value"));
            }
        }
        // D is new text: its spaces go as `_`, so a real `_` can't come
        // back. GROUP may name a stored group, whose real `_` it keeps.
        let store = self.project.points().unwrap_or_default();
        let (desc, group) = (carried_name("D", &self.desc)?, carried_group(&store, &self.group)?);
        let name = self.corridors.get(self.corridor).cloned().unwrap_or_default();
        if name.is_empty() {
            return Err("Pick a corridor.".into());
        }
        if let Some(e) = corridor_name_refusal(&name) {
            return Err(e);
        }
        let mut words = vec![name.clone()];
        for (k, v) in [("CODES", &self.codes), ("FROM", &self.from), ("TO", &self.to)] {
            if !v.is_empty() {
                words.push(format!("{k}={v}"));
            }
        }
        if !desc.is_empty() {
            words.push(format!("D={desc}"));
        }
        if !group.is_empty() {
            words.push(format!("GROUP={group}"));
        }
        if !self.n.is_empty() {
            words.push(format!("N={}", self.n));
        }
        let args = words.join(" ");
        let line = format!("RD_POINTCORRIDOR {args}");
        // The typed form's own checks, on the line OK would dispatch.
        let a = point_corridor_args(&args)?;
        if a.name != name {
            return Err(format!("the RD_POINTCORRIDOR line would read the corridor as '{}'", a.name));
        }
        let group_ok = reads_group(&store, a.group.as_deref(), &self.group);
        if a.desc != self.desc || !group_ok {
            return Err("the typed line would read a description or group differently from the values given.".into());
        }
        // Then the corridor and its points, on the project as it is now:
        // an unknown code or an empty station range reopens the dialog.
        let c = named_corridor(&self.project, &name)?;
        corridor_code_points(&self.project, &c, &a)?;
        Ok(line)
    }
}

impl InteractiveCommand for PointCorridorDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTCORRIDOR  {e}. Fix the values:"),
            None => "RD_POINTCORRIDOR  Points from a corridor:".into(),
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

/// The size of the cross that marks a clicked location until Enter, in
/// metres (a preview has no screen-size unit).
fn new_point_prompt(picked: usize) -> String {
    let hint = if picked > 0 { crate::station_pick::TAKE_BACK_HINT } else { "" };
    format!("RD_POINTADD  Pick point {} location{hint}, Enter to finish:", picked + 1)
}

/// A click in a pick that applies at Enter: on the last mark it removes
/// that pick (D4), anywhere else it is the next one.
pub(super) fn pick_or_take_back(picks: &mut Vec<[f64; 3]>, pt: [f64; 3]) {
    if crate::station_pick::on_last_mark(picks.last().copied(), pt) {
        picks.pop();
    } else {
        picks.push(pt);
    }
}

/// Pick point locations; Enter adds them all (`RD_POINTADD AT=…`).
pub(super) struct PickNewPoints {
    opts: String,
    picks: Vec<[f64; 3]>,
}

impl InteractiveCommand for PickNewPoints {
    fn prompt(&self) -> String {
        new_point_prompt(self.picks.len())
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        pick_or_take_back(&mut self.picks, pt);
        CommandStep::NeedPoint
    }
    /// The locations clicked so far (they are added at Enter); the last
    /// one turns red under the cursor: a click there removes it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.picks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picks.is_empty() {
            return CommandStep::Cancel;
        }
        let at: Vec<String> = self.picks.iter().map(|p| format!("{},{},{}", p[0], p[1], p[2])).collect();
        CommandStep::Dispatch(format!("RD_POINTADD AT={} {}", at.join(";"), self.opts).trim().to_owned())
    }
}

/// Save points, redraw them if they're drawn, one undo group. A stored file
/// whose points were all hidden leaves nothing in the drawing to tell, so
/// that counts as drawn too (else DRAW=on after hiding everything would do
/// nothing). Returns whether the points were redrawn.
pub(super) fn points_changed(host: &mut dyn HostApi, p: &Project, store: &civil_engine::points::PointStore, cmd: &str) -> Result<bool, String> {
    // The old points' layers go with the new ones' when erasing, so a
    // deleted point's drawing goes even if its layer is then unused.
    let old = p.points().unwrap_or_default();
    let was_hidden = old.all_hidden();
    p.commit_points(store)?;
    host.push_undo(&undo_cmd(cmd));
    let redraw = was_hidden || points_drawn(host, p, &old.points);
    if redraw {
        draw_points(host, p, store, &old.points)?;
        host.bump_geometry();
    }
    host.set_dirty();
    Ok(redraw)
}

/// The point range from the start of the arguments, and the options.
pub(super) type RangeArgs = (Vec<u32>, Vec<(String, String)>);

pub(super) fn range_args(args: &str, usage: &str) -> Result<RangeArgs, String> {
    let (opts, _, rest) = split_args(args);
    if rest.is_empty() {
        return Err(format!("Give the point numbers: {usage}"));
    }
    let numbers = civil_engine::points::parse_range(&rest.replace(' ', ",")).map_err(|e| format!("{e}. {usage}"))?;
    Ok((numbers, opts))
}

const EDIT_USAGE: &str = "RD_POINTEDIT <number|range> [N=] [E=] [Z=<elev>|Z=-] [D=] [DZ=]";

/// `args` as `RD_POINTEDIT` reads them. Shared with [`PointEditDialog`],
/// so its line reads as the typed form does.
fn edit_args(args: &str) -> Result<(Vec<u32>, civil_engine::points::PointEdit), String> {
    use civil_engine::points::PointEdit;
    let (numbers, opts) = range_args(args, EDIT_USAGE)?;
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    let mut e = PointEdit::default();
    for (k, v) in &opts {
        match k.as_str() {
            "N" => e.northing = Some(num(k, v)?),
            "E" => e.easting = Some(num(k, v)?),
            "Z" => e.elevation = Some(if v == "-" { None } else { Some(num(k, v)?) }),
            "D" => e.desc = Some(v.replace('_', " ")),
            "DZ" => e.dz = Some(num(k, v)?),
            _ => return Err(format!("Unknown option '{k}'. {EDIT_USAGE}")),
        }
    }
    if e == PointEdit::default() {
        return Err(format!("Nothing to change. {EDIT_USAGE}"));
    }
    Ok((numbers, e))
}

/// The points among `numbers` that aren't locked, saying which locked ones
/// were skipped: a locked point is never moved, edited, deleted, renumbered
/// or overwritten (`RD_POINTLOCK`), in the typed commands and their dialogs
/// alike.
fn unlocked_points(host: &mut dyn HostApi, store: &civil_engine::points::PointStore, numbers: &[u32]) -> Vec<u32> {
    let (open, locked): (Vec<u32>, Vec<u32>) = numbers.iter().copied().partition(|n| !store.is_locked(*n));
    if !locked.is_empty() {
        host.push_output(&say_the_buttons(&format!(
            "  {} {} {} locked and {} skipped. Unlock {} with RD_POINTLOCK OFF POINTS={}.",
            one_or(locked.len(), "Point", "Points"),
            civil_engine::points::describe_numbers(&locked),
            one_or(locked.len(), "is", "are"),
            one_or(locked.len(), "was", "were"),
            one_or(locked.len(), "it", "them"),
            civil_engine::points::describe_numbers(&locked)
        )));
    }
    open
}

/// The refusal when every point a command was given is locked.
fn all_locked(numbers: &[u32]) -> String {
    format!(
        "{} {} {} locked; nothing was changed. Unlock {} with RD_POINTLOCK OFF POINTS={}.",
        one_or(numbers.len(), "Point", "Points"),
        civil_engine::points::describe_numbers(numbers),
        one_or(numbers.len(), "is", "are"),
        one_or(numbers.len(), "it", "them"),
        civil_engine::points::describe_numbers(numbers)
    )
}

/// `RD_POINTEDIT <number|range> [N=<northing>] [E=<easting>] [Z=<elev>|Z=-]
/// [D=<desc>] [DZ=<delta>]`: change points (Civil 3D's Point Editor). A
/// range is `12`, `10-20` or `10,12,15-18`. `Z=-` clears the elevation; DZ
/// adds to every elevation in the range (Edit Elevations → datum). N and
/// E move one point only. Locked points are skipped. Bare, with a project
/// open, [`PointEditDialog`] asks for the range and the values; with no
/// points it says so.
pub fn point_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointEditDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let p = project::current(host)?;
        run_point_edit(host, &p, args)
    });
}

/// The typed [`point_edit`], on `p` (the dialogs' checks use it too).
fn run_point_edit(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let (numbers, e) = edit_args(args)?;
    let mut store = p.points()?;
    let found = store.existing(&numbers).map_err(|e| e.to_string())?;
    if found.len() < numbers.len() {
        host.push_output(&format!("  {} in the range have no point.", plural(numbers.len() - found.len(), "number")));
    }
    if (e.northing.is_some() || e.easting.is_some()) && numbers.len() != 1 {
        return Err("N= and E= move one point; give a single number.".into());
    }
    let open = unlocked_points(host, &store, &found);
    if open.is_empty() {
        return Err(all_locked(&found));
    }
    let before = store.clone();
    let shifted = store.edit(&open, &e).map_err(|err| err.to_string())?;
    if let (Some(dz), true) = (e.dz, shifted < open.len()) {
        host.push_output(&format!("  {} without elevation left as they are (DZ={dz}).", plural(open.len() - shifted, "point")));
    }
    points_changed(host, p, &store, "RD_POINTEDIT")?;
    refresh_point_views(host, p, Some(&open), None);
    after_points(host, p, &before, &store, &open, None);
    host.push_info(&format!("Civil-OCS: edited {} {}.", one_or(open.len(), "point", "points"), civil_engine::points::describe_numbers(&open)));
    Ok(())
}

/// The bare `RD_POINTEDIT` dialog: the range of numbers and the values to
/// change (blank leaves one as it is, Z=- clears the elevation), with the
/// project's points shown above them. OK checks the values as the typed
/// form would (the line it dispatches is parsed again, and the points
/// checked as they are now) and dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes
/// nothing.
struct PointEditDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    range: String,
    northing: String,
    easting: String,
    elevation: String,
    desc: String,
    dz: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointEditDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self {
            store,
            range: String::new(),
            northing: String::new(),
            easting: String::new(),
            elevation: String::new(),
            desc: String::new(),
            dz: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Edit Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Changes the fields filled in and leaves the blank ones as they are. Northing and easting move one point only.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "range".into(), label: "Points (e.g. 1-4,9):".into(), default: self.range.clone() })
        .with_control(DialogControl::Text { id: "northing".into(), label: "Northing:".into(), default: self.northing.clone() })
        .with_control(DialogControl::Text { id: "easting".into(), label: "Easting:".into(), default: self.easting.clone() })
        .with_control(DialogControl::Text { id: "elevation".into(), label: "Elevation (m; - removes it):".into(), default: self.elevation.clone() })
        .with_control(DialogControl::Text { id: "desc".into(), label: "Description:".into(), default: self.desc.clone() })
        .with_control(DialogControl::Text { id: "dz".into(), label: "Add to elevation (m):".into(), default: self.dz.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("N", "Northing"), ("E", "Easting"), ("Z", "Elevation"), ("DZ", "Add to elevation"), ("D", "Description")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        for (id, field) in [
            ("range", &mut self.range),
            ("northing", &mut self.northing),
            ("easting", &mut self.easting),
            ("elevation", &mut self.elevation),
            ("desc", &mut self.desc),
            ("dz", &mut self.dz),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // The range is words on the typed line: = or # would be read as an
        // option or a pick there, so it would not be the range given.
        if self.range.contains(['=', '#']) {
            return Err(format!("Points '{}': give numbers, as 1-4,9 (no = or #)", self.range));
        }
        // A value is one word on the line; check it here so a bad one can't
        // ride along as more range words instead.
        let num = |key: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{key}='{v}': needs a number"));
        if !self.northing.is_empty() {
            num("N", &self.northing)?;
        }
        if !self.easting.is_empty() {
            num("E", &self.easting)?;
        }
        if !self.elevation.is_empty() && self.elevation != "-" {
            num("Z", &self.elevation)?;
        }
        if !self.dz.is_empty() {
            num("DZ", &self.dz)?;
        }
        // The description goes as one word, its spaces as `_`. = and #
        // would be read as an option or a pick, and a real _ as a space.
        if let Some(c) = self.desc.chars().find(|c| matches!(c, '=' | '#' | '_')) {
            return Err(format!("Description '{}' has '{c}': it can't hold =, # or _.", self.desc));
        }
        if self.desc.chars().any(|c| c.is_whitespace() && c != ' ') {
            return Err(format!("Description '{}' has a tab or line break.", self.desc));
        }
        let mut line = format!("RD_POINTEDIT {}", self.range);
        for (k, v) in [("N", &self.northing), ("E", &self.easting), ("Z", &self.elevation), ("D", &self.desc), ("DZ", &self.dz)] {
            if !v.is_empty() {
                let v = if k == "D" { v.replace(' ', "_") } else { v.clone() };
                line.push_str(&format!(" {k}={v}"));
            }
        }
        // The typed form's own checks, on the line OK would dispatch.
        let (numbers, e) = edit_args(line.strip_prefix("RD_POINTEDIT ").unwrap())?;
        // Then the command's, on the points as they are now: a number with
        // no point, N or E over more than one, or Z and DZ together.
        let mut store = self.store.clone();
        let found = store.existing(&numbers).map_err(|e| e.to_string())?;
        if (e.northing.is_some() || e.easting.is_some()) && numbers.len() != 1 {
            return Err("N= and E= move one point; give a single number".into());
        }
        let open: Vec<u32> = found.iter().copied().filter(|n| !store.is_locked(*n)).collect();
        if open.is_empty() {
            return Err(all_locked(&found));
        }
        store.edit(&open, &e).map_err(|e| e.to_string())?;
        Ok(line)
    }
}

impl InteractiveCommand for PointEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTEDIT  {e}. Fix the values:"),
            None => "RD_POINTEDIT  Edit points:".into(),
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

/// Which points a transform takes, and how (the parsed options of
/// `RD_POINTMOVE`). `about` is `None` for the selection's centroid.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PointSel {
    All,
    Group(String),
    Numbers(Vec<u32>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PointOp {
    Move { dn: f64, de: f64, dz: f64 },
    Rotate { degrees: f64, about: Option<(f64, f64)> },
    Scale { factor: f64, about: Option<(f64, f64)> },
}

pub(super) const POINTMOVE_USAGE: &str = "RD_POINTMOVE <numbers|*|GROUP=<g>> (DN=<m> DE=<m> [DZ=<m>] | ROTATE=<deg> [ABOUT=<x>,<y>] | SCALE=<k> [ABOUT=<x>,<y>])";

/// `args` as `RD_POINTMOVE` reads them. Shared with [`PointMoveDialog`], so
/// its line reads as the typed form does.
fn move_args(args: &str) -> Result<(PointSel, PointOp), String> {
    let (opts, _, rest) = split_args(args);
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    let (mut dn, mut de, mut dz, mut rot, mut scale, mut about, mut group) = (None, None, None, None, None, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "DN" => dn = Some(num(k, v)?),
            "DE" => de = Some(num(k, v)?),
            "DZ" => dz = Some(num(k, v)?),
            "ROTATE" => rot = Some(num(k, v)?),
            "SCALE" => {
                let f = num(k, v)?;
                if f <= 0.0 {
                    return Err(format!("SCALE={v}: needs a factor above 0"));
                }
                scale = Some(f);
            }
            "ABOUT" => {
                // x,y, easting first, as every typed point.
                let at = typed_point("ABOUT", v)?;
                about = Some((at.n, at.e));
            }
            "GROUP" => group = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}'. {POINTMOVE_USAGE}")),
        }
    }
    let sel = match (group, rest.trim()) {
        (Some(g), "") => PointSel::Group(g),
        (Some(_), _) => return Err(format!("Give point numbers or GROUP=, not both. {POINTMOVE_USAGE}")),
        (None, "*") => PointSel::All,
        (None, "") => return Err(format!("Which points? {POINTMOVE_USAGE}")),
        (None, r) => PointSel::Numbers(civil_engine::points::parse_range(&r.replace(' ', ",")).map_err(|e| format!("{e}. {POINTMOVE_USAGE}"))?),
    };
    let moving = dn.is_some() || de.is_some() || dz.is_some();
    let op = match (moving, rot, scale) {
        (true, None, None) => {
            if about.is_some() {
                return Err("ABOUT= goes with ROTATE or SCALE, not a move.".into());
            }
            PointOp::Move { dn: dn.unwrap_or(0.0), de: de.unwrap_or(0.0), dz: dz.unwrap_or(0.0) }
        }
        (false, Some(degrees), None) => PointOp::Rotate { degrees, about },
        (false, None, Some(factor)) => PointOp::Scale { factor, about },
        (false, None, None) => return Err(format!("Nothing to do. {POINTMOVE_USAGE}")),
        _ => return Err("One operation per command: a move (DN/DE/DZ), ROTATE or SCALE.".into()),
    };
    Ok((sel, op))
}

/// `RD_POINTMOVE <numbers|*|GROUP=<g>> (DN= DE= [DZ=] | ROTATE=<deg>
/// [ABOUT=x,y] | SCALE=<k> [ABOUT=x,y])`: move, rotate or scale points
/// (Civil 3D's Transform Points). Rotation is counter-clockwise in plan, in
/// degrees; scale changes northings and eastings only. The base point is
/// ABOUT, else the centroid of the selected points. Locked points are
/// skipped. Bare, with a project open, [`PointMoveDialog`] asks for the
/// points and the operation; with no points it says so.
pub fn point_move(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointMoveDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let p = project::current(host)?;
        run_point_move(host, &p, args)
    });
}

/// The typed [`point_move`], on `p` (the dialog's checks use it too).
pub(super) fn run_point_move(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    use civil_engine::points::Transform;
    let (sel, op) = move_args(args)?;
    let mut store = p.points()?;
    let numbers: Vec<u32> = match &sel {
        PointSel::All => store.points.iter().map(|q| q.number).collect(),
        PointSel::Group(g) => store.members(g).map_err(|e| e.to_string())?,
        PointSel::Numbers(ns) => {
            let found = store.existing(ns).map_err(|e| e.to_string())?;
            if found.len() < ns.len() {
                host.push_output(&format!("  {} in the range have no point.", plural(ns.len() - found.len(), "number")));
            }
            found
        }
    };
    if numbers.is_empty() {
        return Err("No points selected.".into());
    }
    let numbers = unlocked_points(host, &store, &numbers);
    if numbers.is_empty() {
        return Err("No unlocked points selected: every point is locked.".into());
    }
    let base = |about: Option<(f64, f64)>| {
        about.or_else(|| civil_engine::points::centroid(numbers.iter().filter_map(|n| store.get(*n)))).unwrap_or((0.0, 0.0))
    };
    let (t, what) = match op {
        PointOp::Move { dn, de, dz } => (Transform::Move { dn, de, dz }, format!("moved by N {dn:+.3}, E {de:+.3}, Z {dz:+.3}")),
        PointOp::Rotate { degrees, about } => {
            let b = base(about);
            (Transform::Rotate { angle: degrees.to_radians(), about: b }, format!("rotated {degrees}° counter-clockwise about N {:.3}, E {:.3}", b.0, b.1))
        }
        PointOp::Scale { factor, about } => {
            let b = base(about);
            (Transform::Scale { factor, about: b }, format!("scaled ×{factor} about N {:.3}, E {:.3}", b.0, b.1))
        }
    };
    let before = store.clone();
    let n = store.transform(&numbers, t);
    points_changed(host, p, &store, "RD_POINTMOVE")?;
    refresh_point_views(host, p, Some(&numbers), None);
    after_points(host, p, &before, &store, &numbers, None);
    host.push_info(&format!("Civil-OCS: {} {what}.", plural(n, "point")));
    Ok(())
}

/// The operation choices of [`PointMoveDialog`], in its field's order.
const MOVE_OPS: [&str; 3] = ["Move", "Rotate", "Scale"];

/// The bare `RD_POINTMOVE` dialog: the points (numbers, `*` or a point
/// group when the project has any), the operation and its values, with the
/// project's points shown above them. OK checks the line as the typed form
/// would (it is parsed again, and its points looked up as they are now) and
/// dispatches it; a refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct PointMoveDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    /// The project's point groups, for the group choice.
    groups: Vec<String>,
    points: String,
    /// The chosen group (0 is the point numbers in `points`).
    group: usize,
    /// The chosen operation: 0 move, 1 rotate, 2 scale (`MOVE_OPS`).
    op: usize,
    dn: String,
    de: String,
    dz: String,
    rotate: String,
    scale: String,
    about: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointMoveDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self {
            groups: store.groups.iter().map(|g| g.name.clone()).collect(),
            store,
            points: String::new(),
            group: 0,
            op: 0,
            dn: String::new(),
            de: String::new(),
            dz: String::new(),
            rotate: String::new(),
            scale: String::new(),
            about: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Move / Rotate / Scale Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText {
            text: "Moves, rotates or scales the points. Only the chosen operation's values are used.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "points".into(), label: "Points (e.g. 1-4,9; * for all):".into(), default: self.points.clone() });
        if !self.groups.is_empty() {
            let mut options = vec!["(point numbers)".to_string()];
            options.extend(self.groups.iter().cloned());
            d = d.with_control(DialogControl::Choice { id: "group".into(), label: "Or a point group:".into(), options, default_index: self.group });
        }
        d.with_control(DialogControl::Choice {
            id: "operation".into(),
            label: "Operation:".into(),
            options: MOVE_OPS.iter().map(|s| s.to_string()).collect(),
            default_index: self.op,
        })
        .with_control(DialogControl::Text { id: "dn".into(), label: "Move north (m):".into(), default: self.dn.clone() })
        .with_control(DialogControl::Text { id: "de".into(), label: "Move east (m):".into(), default: self.de.clone() })
        .with_control(DialogControl::Text { id: "dz".into(), label: "Move up (m):".into(), default: self.dz.clone() })
        .with_control(DialogControl::Text { id: "rotate".into(), label: "Rotate by (° counter-clockwise):".into(), default: self.rotate.clone() })
        .with_control(DialogControl::Text { id: "scale".into(), label: "Scale factor:".into(), default: self.scale.clone() })
        .with_control(DialogControl::Text { id: "about".into(), label: "Base point (x,y; blank: the centroid):".into(), default: self.about.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DN", "Move north"), ("DE", "Move east"), ("DZ", "Move up"), ("ROTATE", "Rotate by"), ("SCALE", "Scale factor"), ("ABOUT", "Base point"), ("GROUP", "Point group")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        for (id, field) in [
            ("points", &mut self.points),
            ("dn", &mut self.dn),
            ("de", &mut self.de),
            ("dz", &mut self.dz),
            ("rotate", &mut self.rotate),
            ("scale", &mut self.scale),
            ("about", &mut self.about),
        ] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("operation") {
            if *index < MOVE_OPS.len() {
                self.op = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("group") {
            if *index <= self.groups.len() {
                self.group = *index;
            }
        }
        let mut words = vec!["RD_POINTMOVE".to_string()];
        // A chosen group is the points; the numbers are ignored then. A
        // group name's spaces go as `_`, as the typed line carries them.
        words.push(if self.group > 0 {
            format!("GROUP={}", self.groups[self.group - 1].replace(' ', "_"))
        } else {
            // The range is words on the typed line: = or # would be read as
            // an option or a pick there, so it would not be the range given.
            if self.points.contains(['=', '#']) {
                return Err(format!("Points '{}': give numbers, as 1-4,9 (no = or #)", self.points));
            }
            self.points.clone()
        });
        // Only the operation's own values go on the line; each is one word,
        // so check it here (a bad one would not read back as its value).
        let num = |key: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{key}='{v}': needs a number"));
        let about = || {
            if self.about.is_empty() {
                return Ok(None);
            }
            let (n, e) = self.about.split_once(',').ok_or_else(|| format!("ABOUT='{}': write x,y", self.about))?;
            let (n, e) = (n.trim(), e.trim());
            num("ABOUT", n)?;
            num("ABOUT", e)?;
            Ok::<_, String>(Some((n.to_owned(), e.to_owned())))
        };
        match self.op {
            0 => {
                for (k, v) in [("DN", &self.dn), ("DE", &self.de), ("DZ", &self.dz)] {
                    if !v.is_empty() {
                        num(k, v)?;
                        words.push(format!("{k}={v}"));
                    }
                }
            }
            1 | 2 => {
                let (k, v) = if self.op == 1 { ("ROTATE", &self.rotate) } else { ("SCALE", &self.scale) };
                if !v.is_empty() {
                    num(k, v)?;
                    words.push(format!("{k}={v}"));
                }
                if let Some((n, e)) = about()? {
                    words.push(format!("ABOUT={n},{e}"));
                }
            }
            _ => {}
        }
        let line = words.join(" ");
        // The typed form's own checks, on the line OK would dispatch.
        let (sel, _) = move_args(line.strip_prefix("RD_POINTMOVE ").unwrap())?;
        // Then its look-ups, on the points as they are now: a range or
        // group with no point.
        let numbers: Vec<u32> = match sel {
            PointSel::All => self.store.points.iter().map(|q| q.number).collect(),
            PointSel::Group(g) => {
                // The token reads `_` as a space; a real `_` beside the
                // spaced spelling would select another group.
                let chosen = &self.groups[self.group - 1];
                match self.store.group(&g) {
                    Some(pg) if pg.name.eq_ignore_ascii_case(chosen) => {}
                    _ => return Err(format!("'{chosen}': the typed line would read another point group; rename one first")),
                }
                self.store.members(&g).map_err(|e| e.to_string())?
            }
            PointSel::Numbers(ns) => self.store.existing(&ns).map_err(|e| e.to_string())?,
        };
        if numbers.is_empty() {
            return Err("No points selected.".into());
        }
        if numbers.iter().all(|n| self.store.is_locked(*n)) {
            return Err(all_locked(&numbers));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointMoveDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTMOVE  {e}. Fix the values:"),
            None => "RD_POINTMOVE  Move, rotate or scale points:".into(),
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

const DEL_USAGE: &str = "RD_POINTDEL <number|range>";

/// `args` as `RD_POINTDEL` reads them. Shared with [`PointDelDialog`], so
/// its line reads as the typed form does.
fn del_args(args: &str) -> Result<Vec<u32>, String> {
    let (numbers, opts) = range_args(args, DEL_USAGE)?;
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}'. {DEL_USAGE}"));
    }
    Ok(numbers)
}

/// `RD_POINTDEL <number|range>`: delete points, from every group too.
/// There is no confirmation, so they are appended to
/// `points/deleted.json` in the project. Locked points are skipped. Bare,
/// with a project open, [`PointDelDialog`] asks for the numbers; with no
/// points it says so.
pub fn point_del(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointDelDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let p = project::current(host)?;
        run_point_del(host, &p, args)
    });
}

/// The typed [`point_del`], on `p` (the dialog's checks use it too).
pub(super) fn run_point_del(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let numbers = del_args(args)?;
    let mut store = p.points()?;
    let found = store.existing(&numbers).map_err(|e| e.to_string())?;
    let open = unlocked_points(host, &store, &found);
    if open.is_empty() {
        return Err(all_locked(&found));
    }
    let before = store.clone();
    let gone = store.delete(&open);
    let bin = p.dir.join("points").join("deleted.json");
    let mut kept: Vec<civil_engine::points::CogoPoint> =
        civil_engine::damaged::read_or_default(&bin);
    kept.extend(gone);
    std::fs::create_dir_all(bin.parent().unwrap()).map_err(|e| format!("{}: {e}", bin.display()))?;
    // The bin holds every earlier delete: a half write (disk full, a killed
    // process) must not take it with it. If this fails, points.json is not
    // written either, so the delete as a whole is not applied.
    civil_engine::project::write_atomic(&bin, civil_engine::finite::json(&kept, true, &bin.display().to_string())?)?;
    points_changed(host, p, &store, "RD_POINTDEL")?;
    // Dropped from the views too, so a number used again later isn't projected.
    refresh_point_views(host, p, Some(&open), Some(&|n| (!open.contains(&n)).then_some(n)));
    after_points(host, p, &before, &store, &open, None);
    host.push_info(&format!(
        "Civil-OCS: deleted {} {} ({} left). {} kept in {}.",
        one_or(open.len(), "point", "points"),
        civil_engine::points::describe_numbers(&open),
        store.points.len(),
        one_or(open.len(), "It is", "They are"),
        bin.display()
    ));
    Ok(())
}

/// The bare `RD_POINTDEL` dialog: the numbers to delete, above the
/// project's points. OK checks the values as the typed form would (the
/// line it dispatches is parsed again, and the points checked as they are
/// now) and dispatches it; a refusal reopens the dialog with the message
/// and the values as given. Cancel deletes nothing.
struct PointDelDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    range: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointDelDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self { store, range: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Delete Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Deletes the points, from their point groups too, without asking again. They are kept in points/deleted.json in the project.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "range".into(), label: "Points (e.g. 1-4,9):".into(), default: self.range.clone() })
        .submit_label("Delete")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Text(t)) = values.get("range") {
            self.range = t.trim().to_owned();
        }
        // The range is words on the typed line: = or # would be read as an
        // option or a pick there, so it would not be the range given.
        if self.range.contains(['=', '#']) {
            return Err(format!("Points '{}': give numbers, as 1-4,9 (no = or #)", self.range));
        }
        let line = format!("RD_POINTDEL {}", self.range);
        // The typed form's own checks, on the line OK would dispatch.
        let numbers = del_args(line.strip_prefix("RD_POINTDEL ").unwrap())?;
        // Then the command's, on the points as they are now: a number with
        // no point, or every point locked.
        let found = self.store.existing(&numbers).map_err(|e| e.to_string())?;
        if found.iter().all(|n| self.store.is_locked(*n)) {
            return Err(all_locked(&found));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointDelDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTDEL  {e}. Fix the values:"),
            None => "RD_POINTDEL  Delete points:".into(),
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

/// The typed `RD_POINTRENUMBER` arguments, or a message. Shared with
/// [`PointRenumberDialog`], so its line reads as the typed form does.
struct RenumberArgs {
    numbers: Vec<u32>,
    add: i64,
}

const RENUMBER_USAGE: &str = "RD_POINTRENUMBER <range> ADD=<offset>";

/// `args` as `RD_POINTRENUMBER` reads them.
fn renumber_args(args: &str) -> Result<RenumberArgs, String> {
    let (numbers, opts) = range_args(args, RENUMBER_USAGE)?;
    let mut add = None;
    for (k, v) in &opts {
        match k.as_str() {
            "ADD" => add = Some(v.parse::<i64>().ok().filter(|a| *a != 0).ok_or_else(|| format!("ADD={v}: needs a whole number other than 0"))?),
            _ => return Err(format!("Unknown option '{k}'. {RENUMBER_USAGE}")),
        }
    }
    let add = add.ok_or_else(|| format!("Give ADD=<offset>. {RENUMBER_USAGE}"))?;
    Ok(RenumberArgs { numbers, add })
}

/// `RD_POINTRENUMBER <range> ADD=<offset>`: add `offset` to the numbers of
/// the points in the range (Civil 3D's Renumber with an additive factor),
/// in point groups too. Refused when a new number is used by a point
/// outside the range (a locked one is named). Locked points are skipped.
/// Bare, with a project open, [`PointRenumberDialog`] asks for the range and
/// the offset; with no points it says so.
pub fn point_renumber(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PointRenumberDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        let p = project::current(host)?;
        run_point_renumber(host, &p, args)
    });
}

/// The typed [`point_renumber`], on `p` (the dialog's checks use it too).
fn run_point_renumber(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let a = renumber_args(args)?;
    let add = a.add;
    let mut store = p.points()?;
    let found = store.existing(&a.numbers).map_err(|e| e.to_string())?;
    let open = unlocked_points(host, &store, &found);
    if open.is_empty() {
        return Err(all_locked(&found));
    }
    let before = store.clone();
    store.renumber(&open, add).map_err(|e| e.to_string())?;
    points_changed(host, p, &store, "RD_POINTRENUMBER")?;
    refresh_point_views(host, p, Some(&open), Some(&|n| Some(if open.contains(&n) { (n as i64 + add) as u32 } else { n })));
    let to: Vec<u32> = open.iter().map(|n| (*n as i64 + add) as u32).collect();
    after_points(host, p, &before, &store, &[open.clone(), to.clone()].concat(), None);
    host.push_info(&format!(
        "Civil-OCS: renumbered {} {} to {}.",
        one_or(open.len(), "point", "points"),
        civil_engine::points::describe_numbers(&open),
        civil_engine::points::describe_numbers(&to)
    ));
    Ok(())
}

/// The bare `RD_POINTRENUMBER` dialog: the range of numbers and the offset
/// (ADD), with the project's points shown above them. OK checks the values
/// as the typed form would (the line it dispatches is parsed again, and the
/// points checked as they are now) and dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes nothing.
struct PointRenumberDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    range: String,
    add: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointRenumberDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        Self { store, range: String::new(), add: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Renumber Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Adds a number to the point numbers in the range, in point groups too. Refused when a new number is below 1 or belongs to a point outside the range.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "range".into(), label: "Points (e.g. 1-4,9):".into(), default: self.range.clone() })
        .with_control(DialogControl::Text { id: "add".into(), label: "Add to each number (negative lowers):".into(), default: self.add.clone() })
        .submit_label("Renumber")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("ADD", "Add to each number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        for (id, field) in [("range", &mut self.range), ("add", &mut self.add)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // The range is words on the typed line: = or # would be read as an
        // option or a pick there, so it would not be the range given.
        if self.range.contains(['=', '#']) {
            return Err(format!("Points '{}': give numbers, as 1-4,9 (no = or #)", self.range));
        }
        // One number, or the words after it would become more range.
        if self.add.split_whitespace().count() > 1 {
            return Err(format!("ADD='{}': one whole number", self.add));
        }
        let line = format!("RD_POINTRENUMBER {} ADD={}", self.range, self.add);
        // The typed form's own checks, on the line OK would dispatch.
        let a = renumber_args(line.strip_prefix("RD_POINTRENUMBER ").unwrap())?;
        // Then the command's, on the points as they are now: a number with
        // no point, or a new one below 1 or used by a point outside the
        // range.
        let mut store = self.store.clone();
        let found = store.existing(&a.numbers).map_err(|e| e.to_string())?;
        let open: Vec<u32> = found.iter().copied().filter(|n| !store.is_locked(*n)).collect();
        if open.is_empty() {
            return Err(all_locked(&found));
        }
        store.renumber(&open, a.add).map_err(|e| e.to_string())?;
        Ok(line)
    }
}

impl InteractiveCommand for PointRenumberDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTRENUMBER  {e}. Fix the values:"),
            None => "RD_POINTRENUMBER  Renumber points:".into(),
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

const LOCK_USAGE: &str = "RD_POINTLOCK ON|OFF POINTS=<range>|GROUP=<group>";

/// The typed `RD_POINTLOCK` arguments, or a message. Shared with
/// [`PointLockDialog`], so its line reads as the typed form does.
#[derive(Debug, Clone, PartialEq)]
struct PointLockArgs {
    on: bool,
    numbers: Vec<u32>,
}

/// `args` as `RD_POINTLOCK` reads them (`store` resolves GROUP=).
fn lock_args(args: &str, store: &civil_engine::points::PointStore) -> Result<PointLockArgs, String> {
    let (opts, _, rest) = split_args(args);
    let on = match rest.trim().to_ascii_uppercase().as_str() {
        "ON" => true,
        "OFF" => false,
        "" => return Err(format!("Give ON or OFF. {LOCK_USAGE}")),
        other => return Err(format!("'{other}' is not ON or OFF. {LOCK_USAGE}")),
    };
    let (mut points, mut group) = (None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "POINTS" => points = Some(civil_engine::points::parse_range(&v.replace(' ', ",")).map_err(|e| format!("{e}. {LOCK_USAGE}"))?),
            "GROUP" => group = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}'. {LOCK_USAGE}")),
        }
    }
    let numbers = match (points, group) {
        (Some(p), None) => p,
        (None, Some(g)) => {
            let m = store.members(&g).map_err(|e| e.to_string())?;
            if m.is_empty() {
                return Err(format!("Point group '{g}' has no points."));
            }
            m
        }
        (None, None) => return Err(format!("Give POINTS=<range> or GROUP=<group>. {LOCK_USAGE}")),
        (Some(_), Some(_)) => return Err("Give POINTS= or GROUP=, not both.".into()),
    };
    Ok(PointLockArgs { on, numbers })
}

/// `RD_POINTLOCK ON|OFF POINTS=<range>|GROUP=<group>`: lock or unlock
/// points (Civil 3D's Point Lock / survey point protection). A locked
/// point stays stored as locked, and every command that would move, edit,
/// delete, renumber or overwrite it skips it and says which. `GROUP` takes
/// an existing point group (All Points locks every point). Bare, with a
/// project open,
/// [`PointLockDialog`] asks for the action and the points or group; with no
/// points it says so.
pub fn point_lock(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match PointLockDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no points. Add some with RD_POINTADD.", p.name)),
            };
        }
        run_point_lock(host, &p, args)
    });
}

/// The typed [`point_lock`], on `p` (the dialog's checks use it too).
fn run_point_lock(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let mut store = p.points()?;
    let a = lock_args(args, &store)?;
    let found = store.existing(&a.numbers).map_err(|e| e.to_string())?;
    if found.len() < a.numbers.len() {
        host.push_output(&format!("  {} given {} no point.", plural(a.numbers.len() - found.len(), "number"), one_or(a.numbers.len() - found.len(), "has", "have")));
    }
    let already = found.iter().filter(|n| store.is_locked(**n) == a.on).count();
    let changed = store.set_locked(&found, a.on);
    p.commit_points(&store)?;
    let verb = if a.on { "locked" } else { "unlocked" };
    let mut msg = format!(
        "Civil-OCS: {verb} {} ({}); {} {} locked in the project.",
        plural(changed, "point"),
        civil_engine::points::describe_numbers(&found),
        plural(store.locked.len(), "point"),
        one_or(store.locked.len(), "is", "are")
    );
    if already > 0 {
        msg.push_str(&format!(" {already} were already {}.", if a.on { "locked" } else { "unlocked" }));
    }
    host.push_info(&msg);
    Ok(())
}

/// The action choices of [`PointLockDialog`], in its field's order.
const LOCK_ACTIONS: [&str; 2] = ["Lock", "Unlock"];

/// The bare `RD_POINTLOCK` dialog: the action and the points (numbers, or
/// one of the project's point groups), with the project's points shown
/// above them. OK checks the line as the typed form would (it is parsed
/// again, and its points looked up as they are now) and dispatches it; a
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct PointLockDialog {
    /// The project's points when the dialog opened: what OK checks against.
    store: civil_engine::points::PointStore,
    /// What locking does, and which points are locked now.
    info: String,
    /// The project's point groups, for the group choice.
    groups: Vec<String>,
    /// The chosen action: 0 lock, 1 unlock (`LOCK_ACTIONS`).
    action: usize,
    /// The chosen group (0 is the point numbers in `points`).
    group: usize,
    points: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PointLockDialog {
    fn new(store: civil_engine::points::PointStore) -> Self {
        let locked = if store.locked.is_empty() {
            "No points are locked.".to_string()
        } else {
            format!("Locked: {}.", civil_engine::points::describe_numbers(&store.locked))
        };
        let info = format!("Locked points are skipped by Edit, Move / Rotate / Scale, Renumber and Delete. {locked}");
        Self {
            groups: store.groups.iter().map(|g| g.name.clone()).collect(),
            store,
            info,
            action: 0,
            group: 0,
            points: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no points.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let store = p.points()?;
        Ok((!store.points.is_empty()).then(|| Self::new(store)))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Lock Points").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = std::iter::once("(none)".to_string()).chain(self.groups.iter().cloned()).collect();
        d.with_control(DialogControl::InfoText { text: self.info.clone(), align_h: None })
            .with_control(DialogControl::Choice { id: "action".into(), label: "Action:".into(), options: LOCK_ACTIONS.iter().map(|s| s.to_string()).collect(), default_index: self.action })
            .with_control(DialogControl::Text { id: "points".into(), label: "Points (e.g. 1-4,9):".into(), default: self.points.clone() })
            .with_control(DialogControl::Choice { id: "group".into(), label: "Or a point group:".into(), options, default_index: self.group })
            .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GROUP", "Point group"), ("POINTS", "Points")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Text(t)) = values.get("points") {
            self.points = t.trim().to_owned();
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("action") {
            if *index < LOCK_ACTIONS.len() {
                self.action = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("group") {
            if *index <= self.groups.len() {
                self.group = *index;
            }
        }
        let action = if self.action == 0 { "ON" } else { "OFF" };
        let line = if self.group > 0 {
            if !self.points.is_empty() {
                return Err("Give points or a group, not both".into());
            }
            let chosen = &self.groups[self.group - 1];
            let token = carried_token(chosen).ok_or_else(|| format!("'{chosen}': the typed line can't carry this point group's name"))?;
            if !reads_group(&self.store, Some(&token), chosen) {
                return Err(format!("'{chosen}': the typed line would read another point group; rename one first"));
            }
            format!("RD_POINTLOCK {action} GROUP={token}")
        } else {
            if self.points.is_empty() {
                return Err("Give the point numbers, or choose a group".into());
            }
            // The range is one word on the typed line: = or # would be read
            // as an option or a pick there, so it would not be the range given.
            if self.points.contains(['=', '#']) {
                return Err(format!("Points '{}': give numbers, as 1-4,9 (no = or #)", self.points));
            }
            format!("RD_POINTLOCK {action} POINTS={}", self.points)
        };
        // The typed form's own checks, on the line OK would dispatch.
        let a = lock_args(line.strip_prefix("RD_POINTLOCK ").unwrap(), &self.store)?;
        // Then the command's, on the points as they are now: a range or
        // group with no point.
        let found = self.store.existing(&a.numbers).map_err(|e| e.to_string())?;
        if found.is_empty() {
            return Err("No points selected.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for PointLockDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_POINTLOCK  {e}. Fix the values:"),
            None => "RD_POINTLOCK  Lock points:".into(),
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

/// `RD_POINTNEXT [<number>]`: the number new points start from, stored in
/// the project (`RD_POINTADD`, `RD_POINTALIGN`, `RD_POINTSURF`,
/// `RD_POINTINTERP`, `RD_POINTSLOPE`, `RD_POINTINT`, `RD_POINTCORRIDOR`
/// and point imports all skip used numbers from it). With a number it is
/// set; with none it is shown.
pub fn point_next(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        run_point_next(host, &p, args)
    });
}

/// The [`point_next`] body on `p`.
fn run_point_next(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let mut store = p.points()?;
    let text = args.trim();
    if !text.is_empty() {
        let n: u32 = text.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("RD_POINTNEXT {text}: give one whole number above 0."))?;
        store.next_number = Some(n);
        p.commit_points(&store)?;
        host.push_info(&format!(
            "Civil-OCS: new points now start from number {n}; the next free number is {} (used numbers are skipped).",
            store.free_numbers(None, 1)[0]
        ));
        return Ok(());
    }
    let next = store.free_numbers(None, 1)[0];
    match store.next_number {
        Some(n) => host.push_info(&format!("Civil-OCS: new points start from number {n}; the next free number is {next} (used numbers are skipped).")),
        None => host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: new points start after the highest number; the next free number is {next}. Set a start with RD_POINTNEXT."
        ))),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord};

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    fn style_groups() -> Vec<(String, Option<civil_engine::points::PointStyle>)> {
        use civil_engine::points::{LabelPos, Labels, Marker, PointStyle};
        let styled = PointStyle { marker: Some(Marker::Circle), size: Some(0.5), label_size: Some(0.3), labels: Labels { number: true, elevation: false, desc: true }, label_pos: LabelPos::SW, draw: false, color: None };
        vec![("Trees".into(), None), ("Edge of Pavement".into(), Some(styled))]
    }

    /// The style step's shown values: marker, size, label size, num, elev, desc, labelpos, draw, clear.
    fn style_shown(def: &DialogDef) -> [String; 9] {
        let shown = |id: &str| {
            def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                DialogControl::Checkbox { id: i, default, .. } if i == id => Some(default.to_string()),
                _ => None,
            })
        };
        ["marker", "size", "labelsize", "num", "elev", "desc", "labelpos", "draw", "clear"].map(|id| shown(id).unwrap_or_else(|| panic!("no {id}")))
    }

    fn pick_group(d: &mut StyleDialog, i: usize) {
        let v = std::collections::HashMap::from([("group".to_string(), DialogValue::Choice { index: i, text: d.groups[i].0.clone() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    }

    fn style_submit(d: &mut StyleDialog, marker: usize, size: &str, label_size: &str, labels: [bool; 3], pos: usize, draw: bool, clear: bool) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("marker".to_string(), DialogValue::Choice { index: marker, text: MARKERS[marker].into() });
        v.insert("labelpos".to_string(), DialogValue::Choice { index: pos, text: LABEL_POS[pos].into() });
        v.insert("size".to_string(), DialogValue::Text(size.into()));
        v.insert("labelsize".to_string(), DialogValue::Text(label_size.into()));
        for (k, b) in [("num", labels[0]), ("elev", labels[1]), ("desc", labels[2]), ("draw", draw), ("clear", clear)] {
            v.insert(k.to_string(), DialogValue::Bool(b));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// U3: the colour in the dialog. A tick says the group has a colour of
    /// its own and a picker holds it; the line carries `COLOR=-` (the
    /// layer's), the stored index while the picker still shows it, or
    /// `r,g,b`. Choosing a colour in the picker ticks the box.
    #[test]
    fn style_dialog_color() {
        use civil_engine::points::{PointColor, PointStyle};
        use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent};
        let groups = || vec![("Trees".to_string(), None), ("Kerb".to_string(), Some(PointStyle { color: Some(PointColor::Aci(1)), ..Default::default() }))];
        let color_of = |def: &DialogDef| {
            let c: Vec<&DialogControl> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
            let own = c.iter().find_map(|c| match c { DialogControl::Checkbox { id, default, .. } if id == "owncolor" => Some(*default), _ => None }).expect("the tick");
            let rgb = c.iter().find_map(|c| match c { DialogControl::Color { id, default, .. } if id == "color" => Some(*default), _ => None }).expect("the picker");
            (own, rgb)
        };
        let submit = |d: &mut StyleDialog, own: bool, rgb: [u8; 3]| {
            let mut v = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
            v.insert("owncolor".into(), DialogValue::Bool(own));
            v.insert("color".into(), DialogValue::Color(rgb));
            dispatch_of(d.on_dialog_response(DialogResponse::Submitted(v)))
        };
        // No style: the layer's colour, the picker on white.
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 0);
        assert_eq!(color_of(&d.modal_dialog().unwrap()), (false, [255, 255, 255]));
        assert!(submit(&mut d, false, [9, 9, 9]).contains(" COLOR=- "), "unticked: the picker is not read");
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 0);
        assert!(submit(&mut d, true, [255, 128, 0]).contains(" COLOR=255,128,0 DRAW=on"));
        // A stored index shows as its colour and stays an index until another is picked.
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 1);
        assert_eq!(color_of(&d.modal_dialog().unwrap()), (true, [255, 0, 0]));
        assert!(submit(&mut d, true, [255, 0, 0]).contains(" COLOR=1 "));
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 1);
        assert!(submit(&mut d, true, [0, 0, 255]).contains(" COLOR=0,0,255 "));
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 1);
        assert!(submit(&mut d, false, [255, 0, 0]).contains(" COLOR=- "));
        // Picking a colour ticks the box in the open dialog.
        let mut d = StyleDialog::new(groups());
        pick_group(&mut d, 0);
        let picked = DialogEvent { control_id: "color".into(), action: "change".into(), value: Some(DialogValue::Color([0, 200, 0])), current_values: Default::default() };
        assert_eq!(d.on_dialog_action(picked), DialogActionResponse::UpdateValues(std::collections::HashMap::from([("owncolor".to_string(), DialogValue::Bool(true))])));
        assert_eq!(color_of(&d.modal_dialog().unwrap()), (true, [0, 200, 0]));
        let other = DialogEvent { control_id: "size".into(), action: "change".into(), value: Some(DialogValue::Text("1".into())), current_values: Default::default() };
        assert_eq!(d.on_dialog_action(other), DialogActionResponse::None);
        // The typed line reads the dialog's line back.
        let line = submit(&mut d, true, [0, 200, 0]);
        assert_eq!(line, "RD_POINTSTYLE Trees MARKER=- SIZE=- LABELSIZE=- LABELS=num,elev,desc LABELPOS=NE COLOR=0,200,0 DRAW=on");
    }

    /// RD_POINTSTYLE's dialog: the group step lists the groups; the style
    /// step shows the picked group's stored style, or the defaults when it
    /// has none. One group skips the group step.
    #[test]
    fn style_dialog_fill() {
        let mut d = StyleDialog::new(style_groups());
        let def = d.modal_dialog().expect("open");
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some("group")) {
            Some(DialogControl::Choice { options, .. }) => assert_eq!(options, &["Trees", "Edge of Pavement"]),
            other => panic!("expected the group Choice, got {other:?}"),
        }
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).all(|c| c.id() != Some("marker")));
        pick_group(&mut d, 1);
        assert_eq!(style_shown(&d.modal_dialog().unwrap()), ["3", "0.5", "0.3", "true", "false", "true", "3", "false", "false"]);

        let mut d = StyleDialog::new(style_groups());
        pick_group(&mut d, 0);
        assert_eq!(style_shown(&d.modal_dialog().unwrap()), ["0", "", "", "true", "true", "true", "0", "true", "false"]);

        let one = StyleDialog::new(style_groups().split_off(1));
        assert_eq!(style_shown(&one.modal_dialog().expect("style step at once")), ["3", "0.5", "0.3", "true", "false", "true", "3", "false", "false"]);
    }

    /// The group rides as the line's leading words: = and # would read as
    /// an option or a pick.
    #[test]
    fn style_dialog_refuses_a_group_name_the_line_cannot_carry() {
        let mut d = StyleDialog::new(vec![("A=B".into(), None)]);
        assert!(matches!(style_submit(&mut d, 0, "", "", [true; 3], 0, true, false), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this point group's name"), "{:?}", d.error);
    }

    /// A group name may contain Clear: the whole rest naming a group is the
    /// name with no flag; otherwise only a last word CLEAR is the flag.
    #[test]
    fn style_split_clear() {
        let s = |rest: &str, groups: &[&str]| split_clear(rest, groups.iter().copied());
        let gs = ["Clear Zone", "Zone", "Clear", "Trees"];
        assert_eq!(s("Clear Zone", &gs), ("Clear Zone".into(), false));
        assert_eq!(s("clear  zone", &gs), ("clear zone".into(), false));
        assert_eq!(s("Clear Zone CLEAR", &gs), ("Clear Zone".into(), true));
        assert_eq!(s("Zone", &gs), ("Zone".into(), false));
        assert_eq!(s("Zone CLEAR", &gs), ("Zone".into(), true));
        assert_eq!(s("Clear", &gs), ("Clear".into(), false));
        assert_eq!(s("Clear clear", &gs), ("Clear".into(), true));
        assert_eq!(s("Trees CLEAR", &gs), ("Trees".into(), true));
        assert_eq!(s("Trees", &gs), ("Trees".into(), false));
        // No such group: a last CLEAR is still the flag, an inner one is name.
        assert_eq!(s("Clear Zone", &["Zone"]), ("Clear Zone".into(), false));
        assert_eq!(s("CLEAR", &["Zone"]), (String::new(), true));
        assert_eq!(s("", &gs), (String::new(), false));
    }

    /// OK dispatches the full typed form (defaults as `-`), or CLEAR; a bad
    /// marker or label size reopens with the error and the values kept;
    /// Cancel at either step ends. Closed, the dialog is not offered again.
    #[test]
    fn style_dialog_responses() {
        let ok = |g: usize, marker, size, label_size, labels, pos, draw, clear| {
            let mut d = StyleDialog::new(style_groups());
            pick_group(&mut d, g);
            let line = dispatch_of(style_submit(&mut d, marker, size, label_size, labels, pos, draw, clear));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            line
        };
        assert_eq!(ok(0, 0, "", "", [true; 3], 0, true, false), "RD_POINTSTYLE Trees MARKER=- SIZE=- LABELSIZE=- LABELS=num,elev,desc LABELPOS=NE COLOR=- DRAW=on");
        assert_eq!(ok(1, 2, " 0.8 ", "1.2", [false, true, false], 1, false, false), "RD_POINTSTYLE Edge of Pavement MARKER=PLUS SIZE=0.8 LABELSIZE=1.2 LABELS=elev LABELPOS=NW COLOR=- DRAW=off");
        assert_eq!(ok(0, 4, "1", "", [false; 3], 2, true, false), "RD_POINTSTYLE Trees MARKER=DOT SIZE=1 LABELSIZE=- LABELS=none LABELPOS=SE COLOR=- DRAW=on");
        assert_eq!(ok(1, 1, "abc", "xyz", [true; 3], 0, true, true), "RD_POINTSTYLE Edge of Pavement CLEAR", "CLEAR ignores the rest");

        for (size, err) in [("0", "size '0' is not a size above 0"), ("-2", "size '-2'"), ("x", "size 'x'")] {
            let mut d = StyleDialog::new(style_groups());
            pick_group(&mut d, 1);
            assert!(matches!(style_submit(&mut d, 2, size, "0.4", [false, false, true], 1, false, false), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(style_shown(&def), ["2", size, "0.4", "false", "false", "true", "1", "false", "false"]);
        }
        for (size, err) in [("0", "label size '0' is not a size above 0"), ("-2", "label size '-2'"), ("x", "label size 'x'")] {
            let mut d = StyleDialog::new(style_groups());
            pick_group(&mut d, 1);
            assert!(matches!(style_submit(&mut d, 2, "0.8", size, [false, false, true], 1, false, false), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert_eq!(style_shown(&d.modal_dialog().expect("reopened")), ["2", "0.8", size, "false", "false", "true", "1", "false", "false"]);
        }

        let mut d = StyleDialog::new(style_groups());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = StyleDialog::new(style_groups());
        pick_group(&mut d, 0);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    use civil_engine::points::{PointGroup, PointStore, Rule};

    /// "Trees" has every part of a rule, "Edge of Pavement" is empty and
    /// referenced by Trees, "Old_Ground" has a name with an underscore.
    fn group_store() -> PointStore {
        let rule = |numbers: Option<&str>, desc: &[&str], elev, groups: &[&str], all: bool| Rule {
            numbers: numbers.map(str::to_owned),
            desc: desc.iter().map(|s| s.to_string()).collect(),
            elev,
            groups: groups.iter().map(|s| s.to_string()).collect(),
            all,
        };
        PointStore {
            points: Vec::new(),
            groups: vec![
                PointGroup {
                    name: "Trees".into(),
                    points: Vec::new(),
                    include: rule(Some("10-20"), &["EP*", "Edge of Pavement"], Some((Some(100.0), Some(150.5))), &["Edge of Pavement"], true),
                    exclude: rule(Some("5"), &["OLD"], Some((None, Some(120.0))), &["Edge of Pavement"], false),
                    style: None,
                },
                PointGroup { name: "Edge of Pavement".into(), ..Default::default() },
                PointGroup { name: "Old_Ground".into(), ..Default::default() },
            ],
            ..Default::default()
        }
    }

    fn grp_choice(d: &mut PointGroupDialog, i: usize) -> CommandStep {
        let v = std::collections::HashMap::from([("group".to_string(), DialogValue::Choice { index: i, text: String::new() })]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn grp_pick(d: &mut PointGroupDialog, i: usize) {
        assert!(matches!(grp_choice(d, i), CommandStep::NeedPoint));
        assert_eq!(d.step, GroupStep::Existing(i));
    }

    fn grp_new(d: &mut PointGroupDialog) {
        let n = d.store.groups.len();
        assert!(matches!(grp_choice(d, n), CommandStep::NeedPoint));
        assert_eq!(d.step, GroupStep::New);
    }

    fn grp_submit(d: &mut PointGroupDialog, texts: &[(&str, &str)], checks: &[(&str, bool)]) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (k, t) in texts {
            v.insert(k.to_string(), DialogValue::Text((*t).into()));
        }
        for (k, b) in checks {
            v.insert(k.to_string(), DialogValue::Bool(*b));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK with nothing changed: every field keeps the value shown.
    fn grp_ok(d: &mut PointGroupDialog) -> CommandStep {
        grp_submit(d, &[], &[])
    }

    /// The ticked groups of a rule's `Points of these groups` box (`G` the
    /// includes, `XG` the excludes), as a comma list.
    fn ticked_groups(def: &DialogDef, prefix: &str) -> Option<String> {
        def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Fields { id, controls, .. } if *id == format!("{prefix}S") => {
                Some(controls.iter().filter_map(|c| match c { DialogControl::Checkbox { label, default: true, .. } => Some(label.clone()), _ => None }).collect::<Vec<_>>().join(", "))
            }
            _ => None,
        })
    }

    fn grp_shown(d: &PointGroupDialog, id: &str) -> String {
        let def = d.modal_dialog().expect("the dialog is open");
        match id {
            "groups" => return ticked_groups(&def, "G").unwrap_or_default(),
            "xgroups" => return ticked_groups(&def, "XG").unwrap_or_default(),
            _ => {}
        }
        def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
            DialogControl::Number { id: i, default, .. } if i == id => Some(default.to_string()),
            DialogControl::Checkbox { id: i, default, .. } if i == id => Some(default.to_string()),
            DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
            _ => None,
        }).unwrap_or_else(|| panic!("no {id}"))
    }

    fn grp_has(d: &PointGroupDialog, id: &str) -> bool {
        let id = match id {
            "groups" => "GS",
            "xgroups" => "XGS",
            id => id,
        };
        d.modal_dialog().expect("open").rows.iter().flat_map(|r| r.controls.iter()).any(|c| c.id() == Some(id))
    }

    fn grp_options(d: &PointGroupDialog) -> Vec<String> {
        d.modal_dialog().expect("open").rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "group" => Some(options.clone()),
            _ => None,
        }).unwrap_or_else(|| panic!("no group choice"))
    }

    /// Run a dialog line's words as `point_group` does (without a host).
    fn run_group_line(store: &mut PointStore, line: &str) -> Result<(), String> {
        let args = line.strip_prefix("RD_POINTGROUP ").expect("a point group line");
        let (opts, _, rest) = split_args(args);
        let (name, all, del, new) = group_flags(&rest);
        let found = store.group_index(&name);
        if del {
            let Some(i) = found else { return Err(format!("No point group named '{name}'.")) };
            store.groups.remove(i);
            return Ok(());
        }
        if new && store.stored_group_index(&name).is_some() {
            return Err(format!("Point group '{name}' already exists."));
        }
        let i = match (new, found) {
            (false, Some(i)) => i,
            _ => {
                store.groups.push(PointGroup { name: name.clone(), ..Default::default() });
                store.groups.len() - 1
            }
        };
        let known: Vec<String> = store.groups.iter().map(|g| g.name.clone()).collect();
        let g = &mut store.groups[i];
        if let Some(a) = all {
            g.include.all = a;
        }
        apply_group_opts(g, &opts, &known)?;
        store.check_groups().map_err(|e| e.to_string())
    }

    /// A new group keeps its spelling: A_B can sit beside A B, while NEW
    /// refuses the same spelling in another case. A typed name being
    /// changed still reads `_` as a space (the literal name first).
    #[test]
    fn new_group_names_do_not_read_underscores_as_spaces() {
        let mut store = group_store();
        store.groups.push(PointGroup { name: "A B".into(), points: vec![], ..Default::default() });
        run_group_line(&mut store, "RD_POINTGROUP A_B NEW DESC=EP*").unwrap();
        assert_eq!(store.group("A_B").unwrap().include.desc, ["EP*".to_string()]);
        assert_eq!(store.groups.iter().filter(|g| g.name == "A B").count(), 1);
        let e = run_group_line(&mut store, "RD_POINTGROUP a_b NEW").unwrap_err();
        assert!(e.contains("already exists"), "{e}");
        run_group_line(&mut store, "RD_POINTGROUP A_B DESC=CL").unwrap();
        assert_eq!(store.group("A_B").unwrap().include.desc, ["CL".to_string()]);
        assert_eq!(store.group("A B").unwrap().include.desc, Vec::<String>::new());
    }

    /// RD_POINTGROUP's dialog: the group step lists the groups and a new
    /// one; the rule step shows what is stored (blank for an empty group).
    /// No groups skips the group step.
    #[test]
    fn group_dialog_fill() {
        let mut d = PointGroupDialog::new(group_store());
        assert_eq!(grp_options(&d), ["Trees", "Edge of Pavement", "Old_Ground", NEW_GROUP]);
        assert!(!grp_has(&d, "numbers"));
        grp_pick(&mut d, 0);
        for (id, want) in [
            ("numbers", "10-20"),
            ("desc", "EP*, Edge of Pavement"),
            ("elevmin", "100"),
            ("elevmax", "150.5"),
            ("groups", "Edge of Pavement"),
            ("all", "true"),
            ("xnumbers", "5"),
            ("xdesc", "OLD"),
            ("xelevmin", ""),
            ("xelevmax", "120"),
            ("xgroups", "Edge of Pavement"),
            ("delete", "false"),
        ] {
            assert_eq!(grp_shown(&d, id), want, "{id}");
        }
        // Hunt (pattern 6): a stored group's name is a field, to rename it.
        assert!(grp_has(&d, "name"));

        // An empty stored rule shows blank fields and ALL off.
        let mut d = PointGroupDialog::new(group_store());
        grp_pick(&mut d, 1);
        for (id, want) in [("numbers", ""), ("desc", ""), ("elevmin", ""), ("elevmax", ""), ("groups", ""), ("all", "false"), ("xnumbers", ""), ("xdesc", ""), ("xelevmin", ""), ("xelevmax", ""), ("xgroups", ""), ("delete", "false")] {
            assert_eq!(grp_shown(&d, id), want, "{id}");
        }

        // No groups: straight to a new one, with a name field.
        let d = PointGroupDialog::new(PointStore::default());
        assert_eq!(d.step, GroupStep::New);
        assert!(!grp_has(&d, "group"));
        assert_eq!(grp_shown(&d, "name"), "Group 1", "a free name is suggested");
        let def = d.modal_dialog().expect("open");
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Point Groups", "Create"));
    }

    /// OK sends the stored rule back through split_args: spaces in
    /// descriptions and group references go out as `_` and come back as
    /// spaces, and a name with an underscore rides through as itself. An
    /// underscore in a description or a group reference would come back as
    /// a space, so it is refused and the dialog reopens with the values.
    #[test]
    fn group_dialog_round_trip() {
        let before = group_store();
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 0);
        let line = dispatch_of(grp_ok(&mut d));
        assert_eq!(
            line,
            "RD_POINTGROUP Trees ALL NUMBERS=10-20 DESC=EP*,Edge_of_Pavement ELEV=100:150.5 GROUPS=Edge_of_Pavement XNUMBERS=5 XDESC=OLD XELEV=:120 XGROUPS=Edge_of_Pavement"
        );
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let (opts, _, rest) = split_args(line.strip_prefix("RD_POINTGROUP ").unwrap());
        let (name, all, _, _) = group_flags(&rest);
        assert_eq!((name.as_str(), all), ("Trees", Some(true)));
        assert_eq!(opts.iter().find(|(k, _)| k == "DESC").unwrap().1, "EP*,Edge_of_Pavement");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert_eq!(after.groups[0], before.groups[0]);

        // A name with an underscore is not transformed.
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 2);
        let line = dispatch_of(grp_ok(&mut d));
        assert!(line.starts_with("RD_POINTGROUP Old_Ground "), "{line}");
        let (_, _, rest) = split_args(line.strip_prefix("RD_POINTGROUP ").unwrap());
        assert_eq!(group_flags(&rest).0, "Old_Ground");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert_eq!(after.group("Old_Ground"), before.group("Old_Ground"));

        // A description with an underscore can't go back.
        let mut store = before.clone();
        store.groups.push(PointGroup { name: "Underscore".into(), include: Rule { desc: vec!["EP_1".into()], ..Default::default() }, ..Default::default() });
        let mut d = PointGroupDialog::new(store);
        grp_pick(&mut d, 3);
        assert!(matches!(grp_ok(&mut d), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("DESC 'EP_1' has an underscore"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
        assert_eq!(grp_shown(&d, "desc"), "EP_1");

        // A group reference really spelled with `_` goes as it is; beside
        // Old Ground, Old Ground's token would find Old_Ground.
        let mut store = before.clone();
        store.groups.push(PointGroup { name: "Ref".into(), include: Rule { groups: vec!["Old_Ground".into()], ..Default::default() }, ..Default::default() });
        let mut d = PointGroupDialog::new(store);
        grp_pick(&mut d, 3);
        let line = dispatch_of(grp_ok(&mut d));
        assert!(line.contains("GROUPS=Old_Ground"), "{line}");
        let mut store = before.clone();
        store.groups.push(PointGroup { name: "Old Ground".into(), ..Default::default() });
        store.groups.push(PointGroup {
            name: "Ref".into(),
            include: Rule { groups: vec!["Old Ground".into()], ..Default::default() },
            ..Default::default()
        });
        let mut d = PointGroupDialog::new(store);
        grp_pick(&mut d, 4);
        assert!(matches!(grp_ok(&mut d), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("its token would find the group 'Old_Ground'"), "{:?}", d.error);
    }

    /// Emptied fields clear their part of the rule with KEY=-; the delete
    /// tick deletes (refused while another group refers to it); New sends
    /// NEW and the typed form's errors reopen the dialog with the values.
    #[test]
    fn group_dialog_responses() {
        let before = group_store();
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 0);
        let empty = ["numbers", "desc", "elevmin", "elevmax", "groups", "xnumbers", "xdesc", "xelevmin", "xelevmax", "xgroups"].map(|k| (k, ""));
        let line = dispatch_of(grp_submit(&mut d, &empty, &[("all", false), ("delete", false)]));
        assert_eq!(line, "RD_POINTGROUP Trees NUMBERS=- DESC=- ELEV=- GROUPS=- ALL=- XNUMBERS=- XDESC=- XELEV=- XGROUPS=-");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert_eq!(after.groups[0], PointGroup { name: "Trees".into(), ..Default::default() });

        // Delete: refused while Trees refers to "Edge of Pavement"; the
        // reopened dialog keeps the tick, and an unreferenced group goes.
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 1);
        assert!(matches!(grp_submit(&mut d, &[], &[("delete", true)]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Group 'Trees' refers to 'Edge of Pavement'; change its rule first."));
        assert_eq!(grp_shown(&d, "delete"), "true");
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 2);
        let line = dispatch_of(grp_submit(&mut d, &[], &[("delete", true)]));
        assert_eq!(line, "RD_POINTGROUP Old_Ground DEL");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert!(after.group("Old_Ground").is_none());

        // New: the name keeps its spaces, NEW is sent, and the rule applies.
        let mut d = PointGroupDialog::new(before.clone());
        grp_new(&mut d);
        let line = dispatch_of(grp_submit(
            &mut d,
            &[("name", " Spot Heights "), ("numbers", "1-5"), ("desc", "SP*"), ("elevmin", "10"), ("elevmax", "20")],
            &[("all", false)],
        ));
        assert_eq!(line, "RD_POINTGROUP Spot Heights NEW NUMBERS=1-5 DESC=SP* ELEV=10:20 GROUPS=- ALL=- XNUMBERS=- XDESC=- XELEV=- XGROUPS=-");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        let g = after.group("Spot Heights").expect("made");
        assert_eq!(g.include.numbers.as_deref(), Some("1-5"));
        assert_eq!(g.include.desc, ["SP*".to_string()]);
        assert_eq!(g.include.elev, Some((Some(10.0), Some(20.0))));

        // New with only a name makes the empty group (Road's Create Cluster).
        let mut d = PointGroupDialog::new(before.clone());
        grp_new(&mut d);
        let line = dispatch_of(grp_submit(&mut d, &[("name", "Empty")], &[]));
        assert_eq!(line, "RD_POINTGROUP Empty NEW NUMBERS=- DESC=- ELEV=- GROUPS=- ALL=- XNUMBERS=- XDESC=- XELEV=- XGROUPS=-");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert_eq!(after.group("Empty").expect("made empty"), &PointGroup { name: "Empty".into(), ..Default::default() });

        // A name in use, or none, reopens the dialog with the values.
        let mut d = PointGroupDialog::new(before.clone());
        grp_new(&mut d);
        assert!(matches!(grp_submit(&mut d, &[("name", "trees")], &[]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Point group 'trees' already exists."));
        assert_eq!(grp_shown(&d, "name"), "trees");
        assert!(matches!(grp_submit(&mut d, &[("name", "  ")], &[]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Give the group a name."));

        // Typed errors reopen with the message and the values as given.
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 1);
        assert!(matches!(grp_submit(&mut d, &[("numbers", "x"), ("desc", "EP*")], &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("NUMBERS=x: 'x' is not a point number"), "{:?}", d.error);
        assert_eq!((grp_shown(&d, "numbers"), grp_shown(&d, "desc")), ("x".to_string(), "EP*".to_string()));
        assert!(d.modal_dialog().unwrap().rows[0].controls[0].id().is_none(), "the error text comes first");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));

        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 1);
        assert!(matches!(grp_submit(&mut d, &[("elevmin", "150"), ("elevmax", "100")], &[]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("ELEV=150:100: the minimum is above the maximum"));

        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 1);
        assert!(matches!(grp_submit(&mut d, &[("groups", "Nowhere")], &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("No point group named 'Nowhere'"), "{:?}", d.error);

        // Cancel at either step dispatches nothing.
        let mut d = PointGroupDialog::new(before.clone());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 0);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// Picking the built-in All Points group and pressing OK is refused in
    /// the dialog, as the typed form refuses its rule change: nothing is
    /// dispatched and the rule step reopens with the message.
    #[test]
    fn group_dialog_refuses_all_points_rule() {
        use civil_engine::points::ALL_POINTS_GROUP;
        let mut store = group_store();
        store.ensure_all_points();
        let i = store.group_index(ALL_POINTS_GROUP).unwrap();
        let mut d = PointGroupDialog::new(store);
        grp_pick(&mut d, i);
        assert!(matches!(grp_ok(&mut d), CommandStep::NeedPoint), "no dispatch");
        let e = d.error.as_deref().expect("an error reopens the dialog");
        assert!(e.contains("'All Points' group holds every point"), "{e}");
        assert!(e.contains("RD_POINTSTYLE All_Points"), "{e}");
        assert!(d.modal_dialog().is_some(), "the rule step stays open");
        // Cancel still closes without dispatching.
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// A range typed with spaces goes out without them: split_args would
    /// otherwise read the `25` after the comma as a separate word and make
    /// a new group called "Trees 25".
    #[test]
    fn group_dialog_numbers_with_spaces() {
        let before = group_store();
        let mut d = PointGroupDialog::new(before.clone());
        grp_pick(&mut d, 0);
        let line = dispatch_of(grp_submit(&mut d, &[("numbers", "10-20, 25"), ("xnumbers", "10 - 20")], &[]));
        assert_eq!(
            line,
            "RD_POINTGROUP Trees ALL NUMBERS=10-20,25 DESC=EP*,Edge_of_Pavement ELEV=100:150.5 GROUPS=Edge_of_Pavement XNUMBERS=10-20 XDESC=OLD XELEV=:120 XGROUPS=Edge_of_Pavement"
        );
        let (opts, _, rest) = split_args(line.strip_prefix("RD_POINTGROUP ").unwrap());
        assert_eq!(group_flags(&rest).0, "Trees");
        assert_eq!(opts.iter().find(|(k, _)| k == "NUMBERS").unwrap().1, "10-20,25");
        assert_eq!(opts.iter().find(|(k, _)| k == "XNUMBERS").unwrap().1, "10-20");
        let mut after = before.clone();
        run_group_line(&mut after, &line).unwrap();
        assert_eq!(after.groups.len(), before.groups.len(), "{:?}", after.groups.iter().map(|g| &g.name).collect::<Vec<_>>());
        assert!(after.group("Trees 25").is_none());
        let g = after.group("Trees").expect("Trees stays");
        assert_eq!(g.include.numbers.as_deref(), Some("10-20,25"));
        assert_eq!(g.exclude.numbers.as_deref(), Some("10-20"));
        // The other parts of the rule are untouched.
        assert_eq!(g.include.desc, before.groups[0].include.desc);
        assert_eq!(g.include.elev, before.groups[0].include.elev);
    }

    use civil_engine::points::{DescKey, Marker};

    /// "EP*" has every field, "Old_Ground" only a code with an underscore,
    /// "TREE" a layer.
    fn key_store() -> Vec<DescKey> {
        vec![
            DescKey {
                code: "EP*".into(),
                layer: Some("C-EP".into()),
                full: Some("Edge of Pavement $1".into()),
                marker: Some(Marker::Circle),
                size: Some(0.5),
                group: Some("Edge of Pavement".into()),
            },
            DescKey { code: "Old_Ground".into(), ..Default::default() },
            DescKey { code: "TREE".into(), layer: Some("C-TREE".into()), ..Default::default() },
        ]
    }

    fn key_text(v: &str) -> DialogValue {
        DialogValue::Text(v.into())
    }

    fn key_choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    fn key_submit(d: &mut DescKeyDialog, vals: &[(&str, DialogValue)]) -> CommandStep {
        let v: std::collections::HashMap<String, DialogValue> = vals.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK (or whatever is given) as the line it dispatches.
    fn key_line(d: &mut DescKeyDialog, vals: &[(&str, DialogValue)]) -> String {
        match key_submit(d, vals) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?} (error {:?})", d.error),
        }
    }

    fn key_pick(d: &mut DescKeyDialog, i: usize) {
        assert!(matches!(key_submit(d, &[("key", key_choice(i))]), CommandStep::NeedPoint));
        assert_eq!(d.step, KeyStep::Existing(i));
    }

    fn key_new(d: &mut DescKeyDialog) {
        let n = d.keys.len();
        assert!(matches!(key_submit(d, &[("key", key_choice(n))]), CommandStep::NeedPoint));
        assert_eq!(d.step, KeyStep::New);
    }

    /// The group a join list shows: blank for None, the group chosen, or
    /// the new group's name from the field below the list.
    fn join_shown(def: &DialogDef) -> String {
        let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let typed = controls.iter().find_map(|c| match c { DialogControl::Text { id, default, .. } if id == super::super::group_pick::NEW_NAME => Some(default.clone()), _ => None }).expect("the new group field");
        match controls.iter().find_map(|c| match c { DialogControl::Choice { id, options, default_index, .. } if id == "group" => Some((options, *default_index)), _ => None }).expect("the group list") {
            (_, 0) => String::new(),
            (options, i) if i + 1 == options.len() => typed,
            (options, i) => options[i].clone(),
        }
    }

    fn key_shown(d: &DescKeyDialog, id: &str) -> String {
        let def = d.modal_dialog().expect("the dialog is open");
        if id == "group" {
            return join_shown(&def);
        }
        def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
            DialogControl::Number { id: i, default, .. } if i == id => Some(default.to_string()),
            DialogControl::Checkbox { id: i, default, .. } if i == id => Some(default.to_string()),
            DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
            _ => None,
        }).unwrap_or_else(|| panic!("no {id}"))
    }

    fn key_has(d: &DescKeyDialog, id: &str) -> bool {
        d.modal_dialog().expect("open").rows.iter().flat_map(|r| r.controls.iter()).any(|c| c.id() == Some(id))
    }

    fn key_options(d: &DescKeyDialog) -> Vec<String> {
        d.modal_dialog().expect("open").rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "key" => Some(options.clone()),
            _ => None,
        }).unwrap_or_else(|| panic!("no key choice"))
    }

    /// Run a dialog line's words as `desc_key` does (without a host).
    fn run_key_line(keys: &mut Vec<DescKey>, line: &str) {
        let args = line.strip_prefix("RD_DESCKEY ").expect("a description key line");
        apply_desc_key(keys, args).expect("the typed form takes it").expect("a change line");
    }

    /// The key step lists the keys and a new one; the fields step shows what
    /// is stored (blank when unset), BEFORE being the key after (so an
    /// unchanged key keeps its place) and blank for the last. No keys skips
    /// the key step.
    #[test]
    fn desc_key_dialog_fill() {
        let mut d = DescKeyDialog::new(key_store());
        assert_eq!(key_options(&d), ["EP*", "Old_Ground", "TREE", NEW_KEY]);
        assert!(!key_has(&d, "layer"));
        key_pick(&mut d, 0);
        for (id, want) in [
            ("layer", "C-EP"),
            ("full", "Edge of Pavement $1"),
            ("marker", "3"),
            ("size", "0.5"),
            ("group", "Edge of Pavement"),
            ("before", "Old_Ground"),
            ("delete", "false"),
        ] {
            assert_eq!(key_shown(&d, id), want, "{id}");
        }
        assert!(!key_has(&d, "code"));

        // Unset fields show blank, and the last key has no BEFORE.
        let mut d = DescKeyDialog::new(key_store());
        key_pick(&mut d, 1);
        for (id, want) in [("layer", ""), ("full", ""), ("marker", "0"), ("size", ""), ("newgroup", "Group 1"), ("before", "TREE"), ("delete", "false")] {
            assert_eq!(key_shown(&d, id), want, "{id}");
        }
        let mut d = DescKeyDialog::new(key_store());
        key_pick(&mut d, 2);
        assert_eq!((key_shown(&d, "layer"), key_shown(&d, "before")), ("C-TREE".to_string(), String::new()));

        // No keys: straight to a new one, with a code field and no delete.
        let d = DescKeyDialog::new(Vec::new());
        assert_eq!(d.step, KeyStep::New);
        assert!(!key_has(&d, "key"));
        assert_eq!(key_shown(&d, "code"), "");
        assert!(!key_has(&d, "delete"));
        let def = d.modal_dialog().expect("open");
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Description Keys", "Create"));
    }

    /// OK sends the typed line for the fields; spaces in FULL ride in quotes
    /// and a code with `_` rides through as itself. A value the typed form
    /// couldn't carry reopens the step with the message and the values.
    #[test]
    fn desc_key_dialog_round_trip() {
        let before = key_store();
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 0);
        let line = key_line(&mut d, &[]);
        assert_eq!(line, "RD_DESCKEY EP* LAYER=C-EP FULL=\"Edge of Pavement $1\" MARKER=CIRCLE SIZE=0.5 GROUP=Edge_of_Pavement BEFORE=Old_Ground");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after, before);

        // Unchanged keys keep their place: the last one has no BEFORE and
        // the middle one is put before the key after it.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 2);
        let line = key_line(&mut d, &[]);
        assert_eq!(line, "RD_DESCKEY TREE LAYER=C-TREE");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after, before);
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 1);
        let line = key_line(&mut d, &[]);
        assert_eq!(line, "RD_DESCKEY Old_Ground BEFORE=TREE");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after, before);

        // A code with an underscore is not transformed.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 1);
        let line = key_line(&mut d, &[]);
        assert!(line.starts_with("RD_DESCKEY Old_Ground "), "{line}");

        // An underscore in FULL rides in quotes (unquoted, the typed form
        // reads it as a space).
        let mut store = before.clone();
        store[0].full = Some("Edge_$1 $*".into());
        let mut d = DescKeyDialog::new(store.clone());
        key_pick(&mut d, 0);
        let line = key_line(&mut d, &[]);
        assert_eq!(line, "RD_DESCKEY EP* LAYER=C-EP FULL=\"Edge_$1 $*\" MARKER=CIRCLE SIZE=0.5 GROUP=Edge_of_Pavement BEFORE=Old_Ground");
        let mut after = store.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after, store);

        // A code with a space can't go on the typed line.
        let mut store = before.clone();
        store[1].code = "EP 1".into();
        let mut d = DescKeyDialog::new(store);
        key_pick(&mut d, 1);
        assert!(matches!(key_submit(&mut d, &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has a space"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());

        // Nor can a FULL with a double quote.
        let mut store = before.clone();
        store[0].full = Some("Edge \"$1\"".into());
        let mut d = DescKeyDialog::new(store);
        key_pick(&mut d, 0);
        assert!(matches!(key_submit(&mut d, &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("double quote"), "{:?}", d.error);
        assert_eq!(key_shown(&d, "full"), "Edge \"$1\"");

        // A stored group with an underscore can't go back (the typed form
        // reads `_` as a space); one with spaces goes out as `_`.
        let mut store = before.clone();
        store[2].group = Some("Old_Ground".into());
        let mut d = DescKeyDialog::new(store);
        key_pick(&mut d, 2);
        assert!(matches!(key_submit(&mut d, &[]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("underscore"), "{:?}", d.error);
        assert_eq!(key_shown(&d, "group"), "Old_Ground");

        // Cancel at either step dispatches nothing.
        let mut d = DescKeyDialog::new(before.clone());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 0);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// Changed fields go out as options and the emptied ones are left off
    /// (which unsets them); New adds, refusing a code in use; Delete sends
    /// DEL; BEFORE moves a key. The typed form's own errors reopen the step
    /// with the message and the values.
    #[test]
    fn desc_key_dialog_responses() {
        let before = key_store();

        // Change: a new layer, marker, size and group.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 2);
        let line = key_line(&mut d, &[("layer", key_text("C-TREE2")), ("marker", key_choice(1)), ("size", key_text("0.25")), ("group", key_text("Trees"))]);
        assert_eq!(line, "RD_DESCKEY TREE LAYER=C-TREE2 MARKER=X SIZE=0.25 GROUP=Trees");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after[2], DescKey { code: "TREE".into(), layer: Some("C-TREE2".into()), marker: Some(Marker::X), size: Some(0.25), group: Some("Trees".into()), ..Default::default() });

        // Emptied fields are left off the line, which unsets them.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 0);
        let line = key_line(&mut d, &[("layer", key_text("")), ("full", key_text("")), ("marker", key_choice(0)), ("size", key_text("")), ("group", key_text(""))]);
        assert_eq!(line, "RD_DESCKEY EP* BEFORE=Old_Ground");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after[0], DescKey { code: "EP*".into(), ..Default::default() });
        assert_eq!(after.len(), before.len());

        // Order: BEFORE moves a key; a new key goes before it too.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 0);
        let line = key_line(&mut d, &[("before", key_text("TREE"))]);
        assert!(line.ends_with(" BEFORE=TREE"), "{line}");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after.iter().map(|k| k.code.as_str()).collect::<Vec<_>>(), ["Old_Ground", "EP*", "TREE"]);

        let mut d = DescKeyDialog::new(before.clone());
        key_new(&mut d);
        let line = key_line(&mut d, &[("code", key_text("BED")), ("before", key_text("EP*"))]);
        assert_eq!(line, "RD_DESCKEY BED BEFORE=EP*");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after.iter().map(|k| k.code.as_str()).collect::<Vec<_>>(), ["BED", "EP*", "Old_Ground", "TREE"]);

        // New with every field, appended last.
        let mut d = DescKeyDialog::new(before.clone());
        key_new(&mut d);
        let line = key_line(
            &mut d,
            &[("code", key_text("SP*")), ("layer", key_text("C-SP")), ("full", key_text("Spot $0")), ("marker", key_choice(4)), ("size", key_text("1")), ("group", key_text("Spot Heights"))],
        );
        assert_eq!(line, "RD_DESCKEY SP* LAYER=C-SP FULL=\"Spot $0\" MARKER=DOT SIZE=1 GROUP=Spot_Heights");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(
            after.last().unwrap(),
            &DescKey { code: "SP*".into(), layer: Some("C-SP".into()), full: Some("Spot $0".into()), marker: Some(Marker::Dot), size: Some(1.0), group: Some("Spot Heights".into()) }
        );

        // New refusing a code in use (any case), none at all, or `*` with
        // nothing set (which would list).
        let mut d = DescKeyDialog::new(before.clone());
        key_new(&mut d);
        assert!(matches!(key_submit(&mut d, &[("code", key_text("ep*"))]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Description key 'ep*' already exists."));
        assert_eq!(key_shown(&d, "code"), "ep*");
        assert!(matches!(key_submit(&mut d, &[("code", key_text("  "))]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Give the key a code."));
        assert!(matches!(key_submit(&mut d, &[("code", key_text("*"))]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would list the keys"), "{:?}", d.error);

        // Delete, from a stored key.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 1);
        let line = key_line(&mut d, &[("delete", DialogValue::Bool(true))]);
        assert_eq!(line, "RD_DESCKEY Old_Ground DEL");
        let mut after = before.clone();
        run_key_line(&mut after, &line);
        assert_eq!(after.iter().map(|k| k.code.as_str()).collect::<Vec<_>>(), ["EP*", "TREE"]);

        // Typed errors reopen with the message and the values as given.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 2);
        assert!(matches!(key_submit(&mut d, &[("size", key_text("x")), ("layer", key_text("C-X"))]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("SIZE=x: a size above 0"));
        assert_eq!((key_shown(&d, "size"), key_shown(&d, "layer")), ("x".to_string(), "C-X".to_string()));
        assert!(d.modal_dialog().unwrap().rows[0].controls[0].id().is_none(), "the error text comes first");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));

        // A size that is infinite would not save.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 2);
        assert!(matches!(key_submit(&mut d, &[("size", key_text("inf"))]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("SIZE=inf: a size above 0"));

        // BEFORE must name a key; the typed form says so.
        let mut d = DescKeyDialog::new(before.clone());
        key_pick(&mut d, 2);
        assert!(matches!(key_submit(&mut d, &[("before", key_text("NOWHERE"))]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("BEFORE=NOWHERE: no such key"));
        assert_eq!(key_shown(&d, "before"), "NOWHERE");
    }

    #[test]
    fn int_leg_parsing() {
        use LegBase::*;
        assert_eq!(parse_int_legs("DIRDIR", "1:45,2:120").unwrap(), [(Number(1), 45.0, 0.0), (Number(2), 120.0, 0.0)]);
        assert_eq!(
            parse_int_legs("DIRDIST", "1000,500:45:R2,7:30:L1.5").unwrap(),
            [(At(Point::new(500.0, 1000.0)), 45.0, 2.0), (Number(7), 30.0, -1.5)],
            "a coordinate base is x,y: easting first"
        );
        assert_eq!(parse_int_legs("DISTDIST", "3:10,-5,2.5:8:-1").unwrap()[1], (At(Point::new(2.5, -5.0)), 8.0, -1.0));
        for bad in ["1:45", "1:45,2:90,3:10", "1:x,2:90", "1:45,2", "0:45,2:90", "1:45,2:90:q", "a,b:1,2:3"] {
            assert!(parse_int_legs("DIRDIR", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn point_move_options() {
        assert_eq!(move_args("1-3 DN=5 DE=-3").unwrap(), (PointSel::Numbers(vec![1, 2, 3]), PointOp::Move { dn: 5.0, de: -3.0, dz: 0.0 }));
        assert_eq!(move_args("GROUP=Edge_Points ROTATE=90").unwrap(), (PointSel::Group("Edge_Points".into()), PointOp::Rotate { degrees: 90.0, about: None }));
        // ABOUT is x,y (easting first); the operation keeps (northing, easting).
        assert_eq!(move_args("* SCALE=2 ABOUT=100,200").unwrap(), (PointSel::All, PointOp::Scale { factor: 2.0, about: Some((200.0, 100.0)) }));
        assert_eq!(move_args("* SCALE=2 ABOUT=100").unwrap_err(), "ABOUT=100: bad point (give it as x,y)");
        let err = |a: &str| move_args(a).unwrap_err();
        assert!(err("1 DN=1 ROTATE=90").starts_with("One operation per command"));
        assert!(err("1 ROTATE=90 SCALE=2").starts_with("One operation per command"));
        assert!(err("1 DZ=1 ABOUT=0,0").starts_with("ABOUT= goes with"));
        assert!(err("1 GROUP=A DN=1").starts_with("Give point numbers or GROUP="));
        assert!(err("1 SCALE=0").starts_with("SCALE=0"));
        assert!(err("DN=1").starts_with("Which points?"));
        assert!(err("1").starts_with("Nothing to do"));
    }

    /// Points 1-4 and 9; groups Edge (4, 9), Old Ground (1), Lot_1 (2) and
    /// Empty; profiles on two alignments, one with a space.
    fn stake_dialog() -> StakeoutDialog {
        let mut store = renumber_store();
        store.groups.push(PointGroup { name: "Old Ground".into(), points: vec![1], ..Default::default() });
        store.groups.push(PointGroup { name: "Lot_1".into(), points: vec![2], ..Default::default() });
        store.groups.push(PointGroup { name: "Empty".into(), points: vec![], ..Default::default() });
        let profiles = [("Main St", "FG"), ("Main St", "Top Kerb"), ("Ramp", "EG")].map(|(a, f)| (a.to_string(), f.to_string())).to_vec();
        StakeoutDialog::new(vec!["Main St".into(), "Ramp".into()], profiles, store)
    }

    /// The values a test's `points` (0 all, 1 a group, 2 numbers) and
    /// `value` stand for, as the one list gives them (U5). A group the
    /// project does not have can't be chosen from the list: it is given
    /// the way a dialog answered without the list gives it (the mode set,
    /// the name in the value), which the refusals still cover.
    fn which_values(store: &civil_engine::points::PointStore, points: usize, value: &str) -> (Option<usize>, String) {
        use super::super::group_pick::{names, which_index, Which};
        let groups = names(store);
        match points {
            0 => (Some(0), value.to_string()),
            1 => match groups.iter().find(|g| g.eq_ignore_ascii_case(value.trim())) {
                Some(g) => (Some(which_index(&groups, true, &Which::Group(g.clone()))), String::new()),
                None => (None, value.to_string()),
            },
            _ => (Some(which_index(&groups, true, &Which::Numbers)), value.to_string()),
        }
    }

    /// One answer, as the host gives it: the alignment chosen in the open
    /// dialog first (the profile list then holds its profiles), then OK.
    /// `profile` is 0 for None, else the place of the profile among
    /// `d.profiles`, plus one.
    fn stake_submit(d: &mut StakeoutDialog, align: usize, points: usize, value: &str, profile: usize) -> CommandStep {
        if align != d.align {
            let _ = d.on_dialog_action(super::super::dialog_rules::choice_event("alignment", align, &[]));
        }
        let shown = super::super::dialog_rules::narrowed_index(&d.profile_rows(), profile);
        assert_eq!(shown == 0, profile == 0, "profile {profile} is not offered for alignment {align}");
        let (index, value) = which_values(&d.store, points, value);
        let mut v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("value".to_string(), DialogValue::Text(value)),
            ("profile".to_string(), DialogValue::Choice { index: shown, text: String::new() }),
        ]);
        match index {
            Some(index) => drop(v.insert("points".to_string(), DialogValue::Choice { index, text: String::new() })),
            None => d.points = StakeoutPoints::Group,
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn stake_line(d: &mut StakeoutDialog, align: usize, points: usize, value: &str, profile: usize) -> String {
        match stake_submit(d, align, points, value, profile) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    fn stake_parsed(l: &str) -> StakeoutArgs {
        stakeout_args(l.strip_prefix("RD_STAKEOUT ").unwrap()).unwrap()
    }

    /// The first alignment, all points and no profile; profiles say their
    /// alignment; the info gives the point count and the groups; only with
    /// an alignment.
    #[test]
    fn stakeout_dialog_fill() {
        let d = stake_dialog();
        assert_eq!((d.align, d.points, d.value.as_str(), d.profile), (0, StakeoutPoints::All, "", 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Stakeout Report", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == want => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        assert_eq!(choice("alignment"), Some((vec!["Main St".to_string(), "Ramp".into()], 0)));
        assert_eq!(choice("points"), Some((super::super::group_pick::which_options(&super::super::group_pick::names(&d.store), true), 0)));
        // The chosen alignment's profiles (hunt 4: Ramp's EG was offered
        // on Main St, and refused); another alignment brings its own.
        assert_eq!(choice("profile"), Some((vec!["None".to_string(), "FG".into(), "Top Kerb".into()], 0)));
        let mut other = stake_dialog();
        let values = [("profile", DialogValue::Choice { index: 2, text: "Top Kerb".into() })];
        let ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(shown) = other.on_dialog_action(super::super::dialog_rules::choice_event("alignment", 1, &values)) else { panic!("the profile list follows the alignment") };
        assert_eq!(super::super::dialog_rules::control_options(&shown, "profile"), ["None", "EG"]);
        assert_eq!(other.profile, 0, "Main St's Top Kerb is not Ramp's: None");
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "value" && default.is_empty())));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. }
            if text.contains("reports/ in the project") && !text.contains("point(s)") && !text.contains("Point groups:"))), "the groups are in the list, not recited");
        assert!(d.prompt().contains("Stakeout report"));

        let p = crate::project::tests::temp_project("stakeoutfill");
        assert!(StakeoutDialog::from_project(&p).unwrap().is_none());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        let prof = civil_engine::profile::ProfileData {
            name: "FG".into(),
            alignment: "Ramp".into(),
            desc: None,
            source: civil_engine::profile::Source::Layout,
            pvis: vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(500.0, 2.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        p.save_profile(&prof).unwrap();
        p.save_points(&renumber_store()).unwrap();
        let mut d = StakeoutDialog::from_project(&p).unwrap().unwrap();
        d.aligns.sort();
        assert_eq!(d.aligns, ["Main St", "Ramp"]);
        assert_eq!(d.profiles, [("Ramp".to_string(), "FG".to_string())]);
        assert_eq!((d.store.points.len(), d.store.groups.len()), (5, 2));
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly.
    #[test]
    fn stakeout_dialog_lines() {
        let mut d = stake_dialog();
        let l = stake_line(&mut d, 0, 0, "ignored", 0);
        assert_eq!(l, "RD_STAKEOUT Main St");
        assert_eq!(stake_parsed(&l), StakeoutArgs { name: "Main St".into(), ..Default::default() });
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let l = stake_line(&mut stake_dialog(), 0, 1, " edge ", 1);
        assert_eq!(l, "RD_STAKEOUT Main St GROUP=Edge PROFILE=FG");
        let a = stake_parsed(&l);
        assert_eq!((a.name.as_str(), a.group.as_deref(), a.range, a.profile.as_deref()), ("Main St", Some("Edge"), None, Some("FG")));
        let l = stake_line(&mut stake_dialog(), 0, 1, "Old Ground", 2);
        assert_eq!(l, "RD_STAKEOUT Main St GROUP=Old_Ground PROFILE=Top_Kerb");
        let a = stake_parsed(&l);
        assert_eq!((a.group.as_deref(), a.profile.as_deref()), (Some("Old_Ground"), Some("Top_Kerb")));
        let l = stake_line(&mut stake_dialog(), 1, 2, "1 - 3, 9", 3);
        assert_eq!(l, "RD_STAKEOUT Ramp POINTS=1-3,9 PROFILE=EG");
        assert_eq!(stake_parsed(&l).range, Some(vec![1, 2, 3, 9]));
        // A range with some numbers that aren't points is still reported.
        assert_eq!(stake_line(&mut stake_dialog(), 1, 2, "3-7", 0), "RD_STAKEOUT Ramp POINTS=3-7");

        // The typed form is unchanged.
        let a = stakeout_args("Main St group=Old_Ground profile=FG").unwrap();
        assert_eq!((a.name.as_str(), a.group.as_deref(), a.profile.as_deref()), ("Main St", Some("Old_Ground"), Some("FG")));
        assert_eq!(stakeout_args("POINTS=1 #1F").unwrap().hex.as_deref(), Some("1F"));
        assert_eq!(stakeout_args("GROUP=A").unwrap().opts, [("GROUP".to_string(), "A".to_string())]);
        assert_eq!(stakeout_args("A GROUP=B POINTS=1").unwrap_err(), "Give GROUP= or POINTS=, not both.");
        assert!(stakeout_args("A POINTS=x").unwrap_err().contains("not a point number"));
        assert!(stakeout_args("A STEP=1").unwrap_err().starts_with("Unknown option 'STEP'"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn stakeout_dialog_refusals_and_cancel() {
        for (align, points, value, profile, want) in [
            (0, 1, "", 0, "Give the point group's name"),
            (0, 1, "Nope", 0, "No point group named 'Nope'"),
            (0, 1, "Old  Ground", 0, "No point group named"),
            (0, 1, "Empty", 0, "No points to stake out"),
            (0, 2, "", 0, "Give the point numbers"),
            (0, 2, "1 2", 0, "need a comma or - between them"),
            (0, 2, "abc", 0, "'abc' is not a point number"),
            (0, 2, "5-2", 0, "runs backwards"),
            (0, 2, "0", 0, "'0' is not a point number"),
            (0, 2, "5-8", 0, "No points to stake out"),
        ] {
            let mut d = stake_dialog();
            assert!(matches!(stake_submit(&mut d, align, points, value, profile), CommandStep::NeedPoint), "{value:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{value:?}: {:?}", d.error);
            assert_eq!((d.align, d.points, d.value.as_str(), d.profile), (align, [StakeoutPoints::All, StakeoutPoints::Group, StakeoutPoints::Range][points], value.trim(), profile), "kept");
            let def = d.modal_dialog().unwrap();
            let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "value" && default == if points == 1 { "" } else { value.trim() })));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index, .. } if id == "profile" && *default_index == super::super::dialog_rules::narrowed_index(&d.profile_rows(), profile))));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Main #1", "A  B", " A", "GROUP=x"] {
            let mut d = StakeoutDialog::new(vec![name.into()], vec![], renumber_store());
            assert!(matches!(stake_submit(&mut d, 0, 0, "", 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        // Profiles PROFILE= would read as another one.
        let profiles = ["A_B", "A B"].iter().map(|n| ("Main".to_string(), n.to_string())).collect();
        let mut d = StakeoutDialog::new(vec!["Main".into()], profiles, renumber_store());
        assert!(matches!(stake_submit(&mut d, 0, 0, "", 2), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this profile's name"), "{:?}", d.error);
        // But "A_B" alone, or beside "A B" picked as itself, goes as is;
        // a name with a real `_` and a space does too (find_named's last
        // tier reads it back).
        let profiles = ["A_B", "A B"].iter().map(|n| ("Main".to_string(), n.to_string())).collect();
        let mut d = StakeoutDialog::new(vec!["Main".into()], profiles, renumber_store());
        assert_eq!(stake_line(&mut d, 0, 0, "", 1), "RD_STAKEOUT Main PROFILE=A_B");
        let profiles = ["X Y_Z", "Q"].iter().map(|n| ("Main".to_string(), n.to_string())).collect();
        let mut d = StakeoutDialog::new(vec!["Main".into()], profiles, renumber_store());
        assert_eq!(stake_line(&mut d, 0, 0, "", 1), "RD_STAKEOUT Main PROFILE=X_Y_Z");
        // A group really named Lot_1 (the underscore is its) goes as it is.
        assert_eq!(stake_line(&mut stake_dialog(), 0, 1, "Lot_1", 0), "RD_STAKEOUT Main St GROUP=Lot_1");
        // With Lot 1 beside Lot_1, Lot 1's token would read Lot_1.
        let mut d = stake_dialog();
        d.store.groups.push(PointGroup { name: "Lot 1".into(), points: vec![2], ..Default::default() });
        assert!(matches!(stake_submit(&mut d, 0, 1, "Lot 1", 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another point group"), "{:?}", d.error);

        let mut d = stake_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Points 1-4 and 9 and the Edge group, plus Old Ground, Lot_1 and Empty.
    fn table_dialog() -> PointTableDialog {
        let mut store = renumber_store();
        store.groups.push(PointGroup { name: "Old Ground".into(), points: vec![1], ..Default::default() });
        store.groups.push(PointGroup { name: "Lot_1".into(), points: vec![2], ..Default::default() });
        store.groups.push(PointGroup { name: "Empty".into(), points: vec![], ..Default::default() });
        PointTableDialog::new(store)
    }

    fn table_submit(d: &mut PointTableDialog, points: usize, value: &str, at: &str) -> CommandStep {
        let (index, value) = which_values(&d.store, points, value);
        let mut v = std::collections::HashMap::from([
            ("value".to_string(), DialogValue::Text(value)),
            ("at".to_string(), DialogValue::Text(at.into())),
        ]);
        match index {
            Some(index) => drop(v.insert("points".to_string(), DialogValue::Choice { index, text: String::new() })),
            None => d.points = PointTablePoints::Group,
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn table_line(d: &mut PointTableDialog, points: usize, value: &str, at: &str) -> String {
        dispatch_of(table_submit(d, points, value, at))
    }

    fn table_parsed(l: &str) -> PointTableArgs {
        point_table_args(l.strip_prefix("RD_POINTTABLE ").unwrap_or(l)).unwrap()
    }

    /// The typed form: GROUP= or POINTS=, and AT as northing,easting; a
    /// picked corner comes back as AT=x:y in drawing coordinates.
    #[test]
    fn point_table_args_parse() {
        assert_eq!(point_table_args("").unwrap(), PointTableArgs::default());
        // AT= is x,y (easting first), typed or picked; kept as (northing, easting).
        let a = point_table_args("GROUP=Trees AT=2000,1000").unwrap();
        assert_eq!((a.group.as_deref(), a.range, a.at), (Some("Trees"), None, Some([1000.0, 2000.0])));
        assert_eq!(point_table_args("POINTS=10-12,15").unwrap().range, Some(vec![10, 11, 12, 15]));
        assert_eq!(point_table_args("AT=2000.5:1000.5").unwrap().at, Some([1000.5, 2000.5]), "a pick is x:y");
        assert_eq!(point_table_args("AT=-2,3").unwrap().at, Some([3.0, -2.0]));
        for bad in ["AT=1", "AT=x,y", "AT=NaN,1", "AT=1,inf", "AT=1:2:3"] {
            assert!(point_table_args(bad).is_err(), "{bad}");
        }
        assert_eq!(point_table_args("GROUP=T POINTS=1").unwrap_err(), "Give GROUP= or POINTS=, not both.");
        assert!(point_table_args("POINTS=x").unwrap_err().contains("not a point number"));
        assert!(point_table_args("STEP=1").unwrap_err().starts_with("Unknown option 'STEP'"));
        assert!(point_table_args("Main").unwrap_err().contains("GROUP= or POINTS="));
        assert!(point_table_args("#1F").unwrap_err().contains("takes no pick"));
    }

    /// The dialog's choices; OK dispatches the typed form with AT, or keeps
    /// the line for the corner pick when AT is blank.
    #[test]
    fn point_table_dialog_fill_and_lines() {
        let d = table_dialog();
        assert_eq!((d.points, d.value.as_str(), d.at.as_str()), (PointTablePoints::All, "", ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Point Table", "Draw"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| {
            ctrls.iter().find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == want => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        assert_eq!(choice("points"), Some((super::super::group_pick::which_options(&super::super::group_pick::names(&d.store), true), 0)));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. }
            if !text.contains("point(s)") && !text.contains("Point groups:"))), "the groups are in the list, not recited");
        assert!(d.prompt().contains("Point table"));

        // The field and the line's AT= are x,y (easting first); the corner
        // is kept as (northing, easting).
        let l = table_line(&mut table_dialog(), 0, "", "500,1000");
        assert_eq!(l, "RD_POINTTABLE AT=500,1000");
        assert_eq!(table_parsed(&l).at, Some([1000.0, 500.0]));
        let l = table_line(&mut table_dialog(), 0, "", " -2 , 3 ");
        assert_eq!(l, "RD_POINTTABLE AT=-2,3");

        // A blank AT keeps the line and picks the corner in this command.
        let mut d = table_dialog();
        assert!(matches!(table_submit(&mut d, 1, "Old Ground", ""), CommandStep::NeedPoint));
        assert_eq!(d.prompt(), "RD_POINTTABLE  Pick the upper-left corner of the table:");
        assert!(d.modal_dialog().is_none(), "the dialog is gone while picking");
        let l = dispatch_of(d.on_point([100.0, 200.0, 0.0]));
        assert_eq!(l, "RD_POINTTABLE GROUP=Old_Ground AT=100:200");
        let a = table_parsed(&l);
        assert_eq!((a.group.as_deref(), a.at), (Some("Old_Ground"), Some([200.0, 100.0])));
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = table_dialog();
        assert!(matches!(table_submit(&mut d, 2, "1 - 3, 9", ""), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(d.on_point([10.0, 20.0, 0.0])), "RD_POINTTABLE POINTS=1-3,9 AT=10:20");
        assert_eq!(table_parsed("POINTS=1-3,9").range, Some(vec![1, 2, 3, 9]));

        let mut d = table_dialog();
        let l = table_line(&mut d, 0, "ignored for all points", "0,0");
        assert_eq!(l, "RD_POINTTABLE AT=0,0");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_table_dialog_refusals_and_cancel() {
        for (points, value, at, want) in [
            (1, "", "", "Give the point group's name"),
            (1, "Nope", "", "No point group named 'Nope'"),
            (1, "Empty", "", "No points to tabulate"),
            (2, "", "", "Give the point numbers"),
            (2, "1 2", "", "need a comma or - between them"),
            (2, "abc", "", "'abc' is not a point number"),
            (2, "5-8", "", "No points to tabulate"),
            (0, "", "abc", "bad point (give it as x,y)"),
            (0, "", "1,NaN", "bad point (give it as x,y)"),
            (0, "", "1:2", "bad point (give it as x,y)"),
        ] {
            let mut d = table_dialog();
            assert!(matches!(table_submit(&mut d, points, value, at), CommandStep::NeedPoint), "{value:?} {at:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{value:?} {at:?}: {:?}", d.error);
            assert_eq!((d.points, d.value.as_str(), d.at.as_str()), ([PointTablePoints::All, PointTablePoints::Group, PointTablePoints::Range][points], value.trim(), at.trim()), "kept");
            let ctrls: Vec<_> = d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).cloned().collect();
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not drawn:"))));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "value" && default == if points == 1 { "" } else { value.trim() })));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "at" && default == at.trim())));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Main #1", "A  B", "GROUP=x"] {
            let mut d = PointTableDialog::new(PointStore { points: vec![], groups: vec![PointGroup { name: name.into(), ..Default::default() }], ..Default::default() });
            assert!(matches!(table_submit(&mut d, 1, name, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        // A group really named Lot_1 goes as it is; with Lot 1 beside it, Lot
        // 1's token would read Lot_1.
        assert_eq!(table_line(&mut table_dialog(), 1, "Lot_1", "0,0"), "RD_POINTTABLE GROUP=Lot_1 AT=0,0");
        let mut d = table_dialog();
        d.store.groups.push(PointGroup { name: "Lot 1".into(), points: vec![2], ..Default::default() });
        assert!(matches!(table_submit(&mut d, 1, "Lot 1", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another point group"), "{:?}", d.error);

        let mut d = table_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn table_point(number: u32, northing: f64, easting: f64, elevation: Option<f64>, desc: &str) -> civil_engine::points::CogoPoint {
        civil_engine::points::CogoPoint { number, name: None, northing, easting, elevation, desc: desc.into(), layer: None }
    }

    /// The closest host these tests can build: a real `CadDocument`,
    /// `CIVIL` XDATA records and the command line. Enough for
    /// [`draw_point_table`].
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        /// The undo labels the command opened, in order.
        undos: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default(), output: Vec::new(), undos: Vec::new() }
        }

        /// Handles of the entities carrying `tag`.
        fn tagged(&self, tag: &Tag) -> Vec<Handle> {
            self.doc
                .entities()
                .filter(|e| Tag::read(self, e.common().handle).is_some_and(|t| &t == tag))
                .map(|e| e.common().handle)
                .collect()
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
            self.undos.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.output.push(msg.into());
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
        /// The entities the test document holds, one page at a time, as the
        /// host's query answers. A record written through `write_record` rides
        /// on its entity, as the real host's entities do.
        fn query_entities(&mut self, query: &str) -> Result<ocs_plugin_api::host::EntityPage, String> {
            let q: serde_json::Value = serde_json::from_str(query).map_err(|e| e.to_string())?;
            let limit = q["limit"].as_u64().unwrap_or(1000) as usize;
            let offset = q["offset"].as_u64().unwrap_or(0) as usize;
            let all: Vec<EntityType> = self
                .doc
                .entities()
                .cloned()
                .map(|mut e| {
                    if let Some(r) = self.records.get(&u64::from(e.common().handle)) {
                        e.common_mut().extended_data.upsert_record(r.clone());
                    }
                    e
                })
                .collect();
            let start = offset.min(all.len());
            let end = (start + limit).min(all.len());
            Ok(ocs_plugin_api::host::EntityPage {
                entities: all[start..end].to_vec(),
                count: all.len() as u64,
                next_offset: (end < all.len()).then_some(end as u64),
            })
        }
    }

    /// Drawing the table again erases the one drawn before: no duplicates
    /// and nothing else in the drawing is touched.
    #[test]
    fn drawing_the_point_table_again_leaves_no_duplicates() {
        let mut host = TestHost::new();
        let a = table_point(1, 1000.0, 2000.0, Some(10.0), "TREE");
        let b = table_point(2, 1010.0, 2020.0, None, "");
        let first = draw_point_table(&mut host, &[&a, &b], [0.0, 0.0], 2.0);
        assert!(first > 0);
        let first_handles = host.tagged(&Tag::point_table());
        assert_eq!(first_handles.len(), first);

        let second = draw_point_table(&mut host, &[&a], [50.0, 0.0], 2.0);
        let second_handles = host.tagged(&Tag::point_table());
        assert_eq!(second_handles.len(), second, "only the new table is tagged");
        assert!(first_handles.iter().all(|h| host.doc.get_entity(*h).is_none()), "the first table's entities are gone");
        assert_eq!(host.doc.entities().count(), second, "nothing else in the drawing was touched");
        let line = second_handles
            .iter()
            .find_map(|&h| match host.doc.get_entity(h) {
                Some(EntityType::Line(l)) => Some(l),
                _ => None,
            })
            .expect("a frame line");
        assert_eq!((line.start.x, line.start.y), (50.0, 0.0), "the new table's corner");
    }

    /// The upper-left corner of the point table in the drawing, from its
    /// frame's first horizontal line.
    fn table_corner(host: &TestHost) -> (f64, f64) {
        host.tagged(&Tag::point_table())
            .iter()
            .find_map(|&h| match host.doc.get_entity(h) {
                Some(EntityType::Line(l)) => Some((l.start.x, l.start.y)),
                _ => None,
            })
            .expect("a frame line")
    }

    /// The typed command: AT is northing,easting, and the table's corner is
    /// drawn at x = easting, y = northing.
    #[test]
    fn the_typed_corner_lands_where_at_says() {
        let p = crate::project::tests::temp_project("pointtabletypedat");
        p.save_points(&renumber_store()).unwrap();
        let mut host = TestHost::new();
        run_point_table(&mut host, &p, point_table_args("AT=1000.5,2000.5").unwrap()).unwrap();
        assert_eq!(table_corner(&host), (1000.5, 2000.5), "AT=x,y lands at that x and y");
    }

    /// A corner picked in the drawing comes back as AT=x:y; the command
    /// draws the table where the click was.
    #[test]
    fn the_picked_corner_lands_where_the_click_was() {
        let p = crate::project::tests::temp_project("pointtablepickedat");
        p.save_points(&renumber_store()).unwrap();
        let mut host = TestHost::new();
        let mut pick = PickPointTableCorner { args: String::new() };
        let line = dispatch_of(pick.on_point([2000.5, 1000.5, 0.0]));
        assert_eq!(line, "RD_POINTTABLE AT=2000.5:1000.5");
        let a = point_table_args(line.strip_prefix("RD_POINTTABLE ").unwrap()).unwrap();
        run_point_table(&mut host, &p, a).unwrap();
        assert_eq!(table_corner(&host), (2000.5, 1000.5), "the click's x and y");
    }

    /// All points, a group with a space, one with `_` and an empty one.
    fn export_dialog() -> PointExportDialog {
        let mut store = renumber_store();
        store.groups.push(PointGroup { name: "Old Ground".into(), points: vec![1], ..Default::default() });
        store.groups.push(PointGroup { name: "Lot_1".into(), points: vec![2], ..Default::default() });
        store.groups.push(PointGroup { name: "Empty".into(), points: vec![], ..Default::default() });
        PointExportDialog::new(std::path::PathBuf::from("/tmp/proj"), "P".into(), store)
    }

    fn export_submit(d: &mut PointExportDialog, format: &str, group: usize, desc: usize, file: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("format".to_string(), DialogValue::Text(format.into())),
            ("group".to_string(), DialogValue::Choice { index: group, text: String::new() }),
            ("desc".to_string(), DialogValue::Choice { index: desc, text: String::new() }),
            ("file".to_string(), DialogValue::Text(file.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn export_line(d: &mut PointExportDialog, format: &str, group: usize, desc: usize, file: &str) -> String {
        match export_submit(d, format, group, desc, file) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    fn export_parsed(l: &str) -> PointExportArgs {
        pointexport_args(l.strip_prefix("RD_POINTEXPORT ").unwrap()).unwrap()
    }

    /// The typed form reads the same keys and defaults as before.
    #[test]
    fn pointexport_args_read_the_typed_form() {
        let a = pointexport_args("").unwrap();
        assert_eq!((a.format.as_str(), a.group, a.full, a.file.as_str()), ("PNEZD", None, false, ""));
        let a = pointexport_args("format=penzd GROUP=Old_Ground DESC=FULL points/out.csv").unwrap();
        assert_eq!((a.format.as_str(), a.group.as_deref(), a.full, a.file.as_str()), ("penzd", Some("Old_Ground"), true, "points/out.csv"));
        assert_eq!(a.fmt, civil_engine::points::PointFormat::parse("PENZD").unwrap());
        assert_eq!(pointexport_args("out file.csv").unwrap().file, "out file.csv");
        assert_eq!(pointexport_args("DESC=x").unwrap_err(), "DESC=x: RAW or FULL");
        assert!(pointexport_args("FOO=1").unwrap_err().contains("Unknown option 'FOO'"));
        assert!(pointexport_args("FORMAT=Q").unwrap_err().contains("is not one of P, N, E, Z, D"));
        assert!(pointexport_args("FORMAT=PN").unwrap_err().contains("needs N and E"));
    }

    /// The first values: PNEZD, all points, RAW and the default file, shown.
    #[test]
    fn pointexport_dialog_fill() {
        let d = export_dialog();
        assert_eq!((d.format.as_str(), d.group, d.full, d.file.as_str()), ("PNEZD", 0, false, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Export Points", "Export"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "format" && default == "PNEZD")));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, options, default_index, .. }
            if id == "group" && *default_index == 0
                && *options == ["All points".to_string(), "Edge".into(), "Old Ground".into(), "Lot_1".into(), "Empty".into()])));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, options, default_index, .. }
            if id == "desc" && *default_index == 0 && *options == ["Raw (as surveyed)".to_string(), "Full (from the description keys)".into()])));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "file" && default.is_empty())));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. }
            if !text.contains("point(s)") && text.contains("points/P.csv in the project"))));
        assert!(d.prompt().contains("Export points"));

        let p = crate::project::tests::temp_project("exportfill");
        assert!(PointExportDialog::from_project(&p).unwrap().is_none());
        p.save_points(&renumber_store()).unwrap();
        let d = PointExportDialog::from_project(&p).unwrap().unwrap();
        assert_eq!((d.store.points.len(), d.store.groups.len(), d.project.as_str()), (5, 2, "P"));
        assert!(d.default_path().ends_with("points/P.csv"));
    }

    /// The blank-file note names the all-points file and the group rule, and
    /// reads the same whatever group is chosen, including after a refusal.
    #[test]
    fn pointexport_dialog_blank_file_note() {
        fn note(d: &PointExportDialog) -> String {
            let def = d.modal_dialog().expect("dialog open");
            def.rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::InfoText { text, .. } if text.contains("blank file") => Some(text.clone()),
                    _ => None,
                })
                .expect("the blank-file note")
        }
        let mut d = export_dialog();
        let before = note(&d);
        assert!(before.contains("points/P.csv in the project"), "{before}");
        assert!(before.contains("<group>.csv there for a group"), "{before}");
        // Choosing "Old Ground" and being refused keeps the same note.
        assert!(matches!(export_submit(&mut d, "Q", 2, 0, ""), CommandStep::NeedPoint));
        assert_eq!(d.group, 2);
        assert_eq!(note(&d), before);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly.
    #[test]
    fn pointexport_relative_file_goes_under_the_project() {
        let tmp = civil_engine::test_support::TempDir::new("ptexport-rel");
        let p = crate::project::Project::create(tmp.path(), "Rel").unwrap();
        assert_eq!(export_path(&p, "LIST"), p.dir.join("points").join("LIST"));
        assert_eq!(export_path(&p, "out/pts.csv"), p.dir.join("points").join("out/pts.csv"));
        let abs = tmp.path().join("elsewhere.csv");
        assert_eq!(export_path(&p, abs.to_str().unwrap()), abs);
    }

    #[test]
    fn pointexport_dialog_lines() {
        let mut d = export_dialog();
        let l = export_line(&mut d, "PNEZD", 0, 0, "");
        assert_eq!(l, "RD_POINTEXPORT FORMAT=PNEZD");
        assert_eq!(export_parsed(&l), PointExportArgs::default());
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let l = export_line(&mut export_dialog(), " PENZD ", 2, 1, "out/my file.csv");
        assert_eq!(l, "RD_POINTEXPORT FORMAT=PENZD GROUP=Old_Ground DESC=FULL out/my file.csv");
        let a = export_parsed(&l);
        assert_eq!((a.format.as_str(), a.group.as_deref(), a.full, a.file.as_str()), ("PENZD", Some("Old_Ground"), true, "out/my file.csv"));

        let mut d = export_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given.
    #[test]
    fn pointexport_dialog_refusals_keep_values() {
        for (format, group, desc, file, want) in [
            ("Q", 0, 0, "", "is not one of P, N, E, Z, D"),
            ("PNE ZD", 0, 0, "", "is not one of P, N, E, Z, D"),
            ("", 0, 0, "", "needs N and E"),
            ("PNEZD", 4, 0, "", "No points to export"),
            ("PNEZD", 0, 0, "#out.csv", "can't carry this file path"),
            ("PNEZD", 0, 0, "a  b.csv", "can't carry this file path"),
            ("PNEZD", 0, 0, "DESC=FULL", "can't carry this file path"),
        ] {
            let mut d = export_dialog();
            assert!(matches!(export_submit(&mut d, format, group, desc, file), CommandStep::NeedPoint), "{format:?} {file:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{format:?} {file:?}: {:?}", d.error);
            assert_eq!((d.format.as_str(), d.group, d.full, d.file.as_str()), (format.trim(), group, desc == 1, file.trim()), "kept");
            let def = d.modal_dialog().unwrap();
            let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "format" && default == format.trim())));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "file" && default == file.trim())));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index, .. } if id == "group" && *default_index == group)));
            assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index, .. } if id == "desc" && *default_index == desc)));
            assert!(d.prompt().contains("Fix the values"));
        }
    }

    /// Points 1-4 and 9, and a group of 4 and 9.
    fn renumber_store() -> PointStore {
        let pt = |number: u32| civil_engine::points::CogoPoint {
            number,
            name: None,
            northing: f64::from(number),
            easting: 0.0,
            elevation: Some(100.0),
            desc: String::new(),
            layer: None,
        };
        PointStore { points: vec![pt(1), pt(2), pt(3), pt(4), pt(9)], groups: vec![PointGroup { name: "Edge".into(), points: vec![4, 9], ..Default::default() }], ..Default::default() }
    }

    fn renumber_dialog() -> PointRenumberDialog {
        PointRenumberDialog::new(renumber_store())
    }

    fn renumber_submit(d: &mut PointRenumberDialog, range: &str, add: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("range".to_string(), DialogValue::Text(range.into())),
            ("add".to_string(), DialogValue::Text(add.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn renumber_line(d: &mut PointRenumberDialog, range: &str, add: &str) -> String {
        match renumber_submit(d, range, add) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTRENUMBER` reads it.
    fn renumber_parsed(l: &str) -> RenumberArgs {
        renumber_args(l.strip_prefix("RD_POINTRENUMBER ").unwrap()).unwrap()
    }

    /// The dialog opens with blank range and ADD and the project's points
    /// counted and numbered above them; and only when the project has points.
    #[test]
    fn point_renumber_dialog_fill() {
        let d = renumber_dialog();
        assert_eq!((d.range.as_str(), d.add.as_str()), ("", ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Renumber Points", "Renumber"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(texts, [("range", String::new()), ("add", String::new())]);
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).all(|c| !matches!(c, DialogControl::InfoText { text, .. } if text.contains("Project '"))), "no recital of the project");

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("renumberfill");
        assert!(PointRenumberDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointRenumberDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_renumber_dialog_ok() {
        let mut d = renumber_dialog();
        let l = renumber_line(&mut d, "1-4", "10");
        assert_eq!(l, "RD_POINTRENUMBER 1-4 ADD=10");
        assert_eq!(renumber_parsed(&l).numbers, [1, 2, 3, 4]);
        assert_eq!(renumber_parsed(&l).add, 10);
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // What RD_POINTRENUMBER then does: 1-4 to 11-14, the group follows,
        // and point 9 is untouched.
        let mut store = renumber_store();
        let a = renumber_parsed(&l);
        let found = store.existing(&a.numbers).unwrap();
        store.renumber(&found, a.add).unwrap();
        assert_eq!(store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [9, 11, 12, 13, 14]);
        assert_eq!(store.groups[0].points, [14, 9]);

        // A comma range, then a negative offset; spaces around the values go.
        let mut d = renumber_dialog();
        let l = renumber_line(&mut d, " 9, 4 ", " 10 ");
        assert_eq!(l, "RD_POINTRENUMBER 9, 4 ADD=10");
        assert_eq!(renumber_parsed(&l).numbers, [4, 9]);
        assert_eq!(renumber_parsed(&l).add, 10);
        let mut d = renumber_dialog();
        let l = renumber_line(&mut d, " 9 ", " -2 ");
        assert_eq!(l, "RD_POINTRENUMBER 9 ADD=-2");
        assert_eq!(renumber_parsed(&l).add, -2);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_renumber_dialog_bad_and_cancel() {
        for (range, add, want) in [
            ("", "2", "Give the point numbers"),
            ("1-x", "2", "not a point number"),
            ("7", "2", "No points numbered 7"),
            ("1-4", "", "Add to each number: needs a whole number"),
            ("1-4", "0", "Add to each number '0': needs a whole number other than 0"),
            ("1-4", "2.5", "Add to each number '2.5': needs a whole number"),
            ("1-4", "2 3", "Add to each number '2 3': one whole number"),
            ("1=4", "2", "no = or #"),
            ("#3", "2", "no = or #"),
            ("1-4", "7", "New numbers already used by other points: 2 → 9"),
            ("1", "-1", "Point 1 + -1 is not a valid point number"),
        ] {
            let mut d = renumber_dialog();
            assert!(matches!(renumber_submit(&mut d, range, add), CommandStep::NeedPoint), "{range:?},{add:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{range:?},{add:?}: {:?}", d.error);
            assert_eq!((d.range.as_str(), d.add.as_str()), (range, add), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // Cancel: nothing dispatched.
        let mut d = renumber_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn del_dialog() -> PointDelDialog {
        PointDelDialog::new(renumber_store())
    }

    fn del_submit(d: &mut PointDelDialog, range: &str) -> CommandStep {
        let v = std::collections::HashMap::from([("range".to_string(), DialogValue::Text(range.into()))]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn del_line(d: &mut PointDelDialog, range: &str) -> String {
        match del_submit(d, range) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTDEL` reads it.
    fn del_parsed(l: &str) -> Vec<u32> {
        del_args(l.strip_prefix("RD_POINTDEL ").unwrap()).unwrap()
    }

    /// The dialog opens with a blank range and the project's points counted
    /// and numbered above it, with the note about deleted.json; and only
    /// when the project has points.
    #[test]
    fn point_del_dialog_fill() {
        let d = del_dialog();
        assert_eq!(d.range, "");
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Delete Points", "Delete"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(texts, [("range", String::new())]);
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("points/deleted.json"), "{info}");

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("delfill");
        assert!(PointDelDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointDelDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the value shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_del_dialog_ok() {
        let mut d = del_dialog();
        let l = del_line(&mut d, "1-4");
        assert_eq!(l, "RD_POINTDEL 1-4");
        assert_eq!(del_parsed(&l), [1, 2, 3, 4]);
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // What RD_POINTDEL then does: 1-4 go, their group entry too, and 9 stays.
        let mut store = renumber_store();
        store.delete(&del_parsed(&l));
        assert_eq!(store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [9]);
        assert_eq!(store.groups[0].points, [9]);

        // A comma range, with spaces around the value: they go.
        let mut d = del_dialog();
        let l = del_line(&mut d, " 9, 4 ");
        assert_eq!(l, "RD_POINTDEL 9, 4");
        assert_eq!(del_parsed(&l), [4, 9]);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the value as given; Cancel deletes nothing.
    #[test]
    fn point_del_dialog_bad_and_cancel() {
        for (range, want) in [
            ("", "Give the point numbers"),
            ("1-x", "not a point number"),
            ("0", "not a point number"),
            ("7", "No points numbered 7"),
            ("1=4", "no = or #"),
            ("#3", "no = or #"),
        ] {
            let mut d = del_dialog();
            assert!(matches!(del_submit(&mut d, range), CommandStep::NeedPoint), "{range:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{range:?}: {:?}", d.error);
            assert_eq!(d.range, range, "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // Cancel: nothing dispatched.
        let mut d = del_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn edit_dialog() -> PointEditDialog {
        PointEditDialog::new(renumber_store())
    }

    /// Submit every text field, those not in `fields` blank.
    fn edit_submit(d: &mut PointEditDialog, fields: &[(&str, &str)]) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["range", "northing", "easting", "elevation", "desc", "dz"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn edit_line(d: &mut PointEditDialog, fields: &[(&str, &str)]) -> String {
        match edit_submit(d, fields) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTEDIT` reads it.
    fn edit_parsed(l: &str) -> (Vec<u32>, civil_engine::points::PointEdit) {
        edit_args(l.strip_prefix("RD_POINTEDIT ").unwrap()).unwrap()
    }

    /// The dialog opens with blank fields and the project's points counted
    /// and numbered above them; and only when the project has points.
    #[test]
    fn point_edit_dialog_fill() {
        let d = edit_dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Edit Points", "Apply"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("range", String::new()),
                ("northing", String::new()),
                ("easting", String::new()),
                ("elevation", String::new()),
                ("desc", String::new()),
                ("dz", String::new())
            ]
        );
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("leaves the blank ones"), "{info}");

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("editfill");
        assert!(PointEditDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointEditDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_edit_dialog_ok() {
        // A description on a range; its spaces go as _.
        let mut d = edit_dialog();
        let l = edit_line(&mut d, &[("range", "1-4"), ("desc", "Main St")]);
        assert_eq!(l, "RD_POINTEDIT 1-4 D=Main_St");
        let (numbers, e) = edit_parsed(&l);
        assert_eq!((numbers.as_slice(), e.desc.as_deref()), (&[1, 2, 3, 4][..], Some("Main St")));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // What RD_POINTEDIT then does: 1-4 get the description, 9 doesn't.
        let mut store = renumber_store();
        let found = store.existing(&numbers).unwrap();
        store.edit(&found, &e).unwrap();
        assert!(store.points.iter().take(4).all(|q| q.desc == "Main St"));
        assert_eq!(store.get(9).unwrap().desc, "");

        // Z=- clears the elevation; spaces around values go.
        let mut d = edit_dialog();
        let l = edit_line(&mut d, &[("range", " 9 "), ("elevation", "-")]);
        assert_eq!(l, "RD_POINTEDIT 9 Z=-");
        assert_eq!(edit_parsed(&l).1.elevation, Some(None));

        // N and E move one point, with the trimmed values.
        let mut d = edit_dialog();
        let l = edit_line(&mut d, &[("range", "9"), ("northing", " 10 "), ("easting", "-2.5")]);
        assert_eq!(l, "RD_POINTEDIT 9 N=10 E=-2.5");
        let (numbers, e) = edit_parsed(&l);
        assert_eq!((numbers.as_slice(), e.northing, e.easting), (&[9][..], Some(10.0), Some(-2.5)));
        let mut store = renumber_store();
        let found = store.existing(&numbers).unwrap();
        store.edit(&found, &e).unwrap();
        let q = store.get(9).unwrap();
        assert_eq!((q.northing, q.easting), (10.0, -2.5));

        // DZ adds to every elevation in the range; 9 stays as it is.
        let mut d = edit_dialog();
        let l = edit_line(&mut d, &[("range", "1-4"), ("dz", "2.5")]);
        assert_eq!(l, "RD_POINTEDIT 1-4 DZ=2.5");
        let (numbers, e) = edit_parsed(&l);
        let mut store = renumber_store();
        let found = store.existing(&numbers).unwrap();
        store.edit(&found, &e).unwrap();
        assert_eq!(store.points.iter().map(|q| q.elevation).collect::<Vec<_>>(), [Some(102.5), Some(102.5), Some(102.5), Some(102.5), Some(100.0)]);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_edit_dialog_bad_and_cancel() {
        for (fields, want) in [
            (vec![("range", "")], "Give the point numbers"),
            (vec![("range", "1-x")], "not a point number"),
            (vec![("range", "0")], "not a point number"),
            (vec![("range", "7"), ("dz", "1")], "No points numbered 7"),
            (vec![("range", "1=4")], "no = or #"),
            (vec![("range", "#3")], "no = or #"),
            (vec![("range", "1-4")], "Nothing to change"),
            (vec![("range", "1-4"), ("northing", "x")], "Northing 'x': needs a number"),
            (vec![("range", "1-4"), ("easting", "1 2")], "Easting '1 2': needs a number"),
            (vec![("range", "1"), ("elevation", "up")], "Elevation 'up': needs a number"),
            (vec![("range", "1-4"), ("dz", "x")], "Add to elevation 'x': needs a number"),
            (vec![("range", "1-4"), ("northing", "5")], "move one point"),
            (vec![("range", "1-4"), ("easting", "5")], "move one point"),
            // Not even when only one of the range's numbers is a point.
            (vec![("range", "1,7"), ("northing", "5")], "move one point"),
            (vec![("range", "1"), ("desc", "Main=St")], "Description 'Main=St' has '='"),
            (vec![("range", "1"), ("desc", "#3")], "Description '#3' has '#'"),
            (vec![("range", "1"), ("desc", "Main_St")], "Description 'Main_St' has '_'"),
            (vec![("range", "1"), ("elevation", "5"), ("dz", "1")], "Give Elevation or Add to elevation, not both"),
        ] {
            let mut d = edit_dialog();
            assert!(matches!(edit_submit(&mut d, &fields), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "range" => &d.range,
                    "northing" => &d.northing,
                    "easting" => &d.easting,
                    "elevation" => &d.elevation,
                    "desc" => &d.desc,
                    _ => &d.dz,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // Cancel: nothing dispatched.
        let mut d = edit_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn move_dialog() -> PointMoveDialog {
        PointMoveDialog::new(renumber_store())
    }

    /// Submit every text field (those not in `fields` blank) and the two
    /// choices.
    fn move_submit(d: &mut PointMoveDialog, fields: &[(&str, &str)], op: usize, group: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["points", "dn", "de", "dz", "rotate", "scale", "about"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("operation".to_string(), DialogValue::Choice { index: op, text: MOVE_OPS[op].into() });
        if !d.groups.is_empty() {
            v.insert("group".to_string(), DialogValue::Choice { index: group, text: String::new() });
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn move_line(d: &mut PointMoveDialog, fields: &[(&str, &str)], op: usize, group: usize) -> String {
        match move_submit(d, fields, op, group) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTMOVE` reads it.
    fn move_parsed(l: &str) -> (PointSel, PointOp) {
        move_args(l.strip_prefix("RD_POINTMOVE ").unwrap()).unwrap()
    }

    /// The dialog opens with blank values, Move chosen and the project's
    /// points counted and numbered above them; the group choice is there
    /// only when the project has groups; and the dialog only with points.
    #[test]
    fn point_move_dialog_fill() {
        let d = move_dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Move / Rotate / Scale Points", "Apply"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("points", String::new()),
                ("dn", String::new()),
                ("de", String::new()),
                ("dz", String::new()),
                ("rotate", String::new()),
                ("scale", String::new()),
                ("about", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("group", vec!["(point numbers)".to_string(), "Edge".to_string()], 0),
                ("operation", MOVE_OPS.iter().map(|s| s.to_string()).collect(), 0)
            ]
        );
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("Only the chosen operation"), "{info}");

        // No groups: no group choice.
        let mut plain = renumber_store();
        plain.groups.clear();
        let d = PointMoveDialog::new(plain);
        assert!(!d.dialog().rows.iter().flat_map(|r| r.controls.iter()).any(|c| c.id() == Some("group")));

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("movefill");
        assert!(PointMoveDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointMoveDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_move_dialog_ok() {
        // A move of a range; only the move's values go on the line.
        let mut d = move_dialog();
        let l = move_line(&mut d, &[("points", " 1-3 "), ("dn", "5"), ("de", "-3"), ("rotate", "90"), ("about", "0,0")], 0, 0);
        assert_eq!(l, "RD_POINTMOVE 1-3 DN=5 DE=-3");
        assert_eq!(move_parsed(&l), (PointSel::Numbers(vec![1, 2, 3]), PointOp::Move { dn: 5.0, de: -3.0, dz: 0.0 }));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // What RD_POINTMOVE then does: 1-3 move by N +5, E -3; 4 stays.
        let mut store = renumber_store();
        store.transform(&[1, 2, 3], civil_engine::points::Transform::Move { dn: 5.0, de: -3.0, dz: 0.0 });
        assert_eq!((store.get(1).unwrap().northing, store.get(1).unwrap().easting), (6.0, -3.0));
        assert_eq!((store.get(4).unwrap().northing, store.get(4).unwrap().easting), (4.0, 0.0));

        // * is every point.
        let mut d = move_dialog();
        assert_eq!(move_line(&mut d, &[("points", "*"), ("dz", "2.5")], 0, 0), "RD_POINTMOVE * DZ=2.5");
        assert_eq!(move_parsed("RD_POINTMOVE * DZ=2.5"), (PointSel::All, PointOp::Move { dn: 0.0, de: 0.0, dz: 2.5 }));

        // A chosen group is the points (the numbers are ignored), and its
        // group name goes on the line; spaces around ABOUT's comma go.
        let mut d = move_dialog();
        let l = move_line(&mut d, &[("points", "1-3"), ("rotate", " 90 "), ("about", " 100 , 200 ")], 1, 1);
        assert_eq!(l, "RD_POINTMOVE GROUP=Edge ROTATE=90 ABOUT=100,200");
        assert_eq!(move_parsed(&l), (PointSel::Group("Edge".into()), PointOp::Rotate { degrees: 90.0, about: Some((200.0, 100.0)) }));

        // Scale, about the centroid when ABOUT is blank.
        let mut d = move_dialog();
        let l = move_line(&mut d, &[("points", "4"), ("scale", "2")], 2, 0);
        assert_eq!(l, "RD_POINTMOVE 4 SCALE=2");
        assert_eq!(move_parsed(&l), (PointSel::Numbers(vec![4]), PointOp::Scale { factor: 2.0, about: None }));

        // A group name's spaces go as _.
        let mut s = renumber_store();
        s.groups.push(PointGroup { name: "Edge Points".into(), points: vec![1, 2], ..Default::default() });
        let mut d = PointMoveDialog::new(s);
        let l = move_line(&mut d, &[("dn", "1")], 0, 2);
        assert_eq!(l, "RD_POINTMOVE GROUP=Edge_Points DN=1");
        assert_eq!(move_parsed(&l).0, PointSel::Group("Edge_Points".into()));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_move_dialog_bad_and_cancel() {
        for (fields, op, want) in [
            (vec![("dn", "5")], 0, "Which points?"),
            (vec![("points", "1-x"), ("dn", "5")], 0, "not a point number"),
            (vec![("points", "0"), ("dn", "5")], 0, "not a point number"),
            (vec![("points", "7"), ("dn", "5")], 0, "No points numbered 7"),
            (vec![("points", "1=4"), ("dn", "5")], 0, "no = or #"),
            (vec![("points", "#3"), ("dn", "5")], 0, "no = or #"),
            (vec![("points", "1-3")], 0, "Nothing to do"),
            (vec![("points", "1-3"), ("dn", "x")], 0, "Move north 'x': needs a number"),
            (vec![("points", "1-3"), ("de", "1 2")], 0, "Move east '1 2': needs a number"),
            (vec![("points", "1-3"), ("dz", "up")], 0, "Move up 'up': needs a number"),
            (vec![("points", "1-3")], 1, "Nothing to do"),
            (vec![("points", "1-3"), ("about", "1,2")], 1, "Nothing to do"),
            (vec![("points", "1-3"), ("scale", "0")], 2, "needs a factor above 0"),
            (vec![("points", "1-3"), ("rotate", "45"), ("about", "100")], 1, "Base point '100': write x,y"),
            (vec![("points", "1-3"), ("rotate", "45"), ("about", "a,b")], 1, "Base point 'a': needs a number"),
        ] {
            let mut d = move_dialog();
            assert!(matches!(move_submit(&mut d, &fields, op, 0), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "points" => &d.points,
                    "dn" => &d.dn,
                    "de" => &d.de,
                    "dz" => &d.dz,
                    "rotate" => &d.rotate,
                    "scale" => &d.scale,
                    _ => &d.about,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!(d.op, op, "operation kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // A group whose name has a real _ is found: the line's GROUP=Edge_Old
        // reads back as it through the one name lookup.
        let mut s = renumber_store();
        s.groups.push(PointGroup { name: "Edge_Old".into(), points: vec![1], ..Default::default() });
        let mut d = PointMoveDialog::new(s);
        assert_eq!(move_line(&mut d, &[("dn", "1")], 0, 2), "RD_POINTMOVE GROUP=Edge_Old DN=1");
        // An empty group selects nothing.
        let mut s = renumber_store();
        s.groups.push(PointGroup { name: "Empty".into(), ..Default::default() });
        let mut d = PointMoveDialog::new(s);
        assert!(matches!(move_submit(&mut d, &[("dn", "1")], 0, 2), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("No points selected"), "{:?}", d.error);
        // Cancel: nothing dispatched.
        let mut d = move_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// "Edge Old" and a literal "Edge_Old": the dialog's choice of the
    /// spaced one would reach the command as Edge_Old, which reads as the
    /// literal one; it refuses instead of moving another group's points.
    #[test]
    fn point_move_dialog_refuses_a_group_that_reads_as_another() {
        let mut s = renumber_store();
        s.groups.push(PointGroup { name: "Edge Old".into(), points: vec![1], ..Default::default() });
        s.groups.push(PointGroup { name: "Edge_Old".into(), points: vec![2], ..Default::default() });
        let mut d = PointMoveDialog::new(s);
        let spaced = d.groups.iter().position(|g| g == "Edge Old").unwrap() + 1;
        assert!(matches!(move_submit(&mut d, &[("dn", "1")], 0, spaced), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another point group"), "{:?}", d.error);
    }

    fn interp_dialog() -> InterpDialog {
        InterpDialog::new(renumber_store())
    }

    /// Submit every text field (those not in `fields` blank) and the
    /// spacing choice.
    fn interp_submit(d: &mut InterpDialog, fields: &[(&str, &str)], spacing: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["p1", "p2", "value", "offset", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("spacing".to_string(), DialogValue::Choice { index: spacing, text: INTERP_SPACING[spacing].into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn interp_line(d: &mut InterpDialog, fields: &[(&str, &str)], spacing: usize) -> String {
        match interp_submit(d, fields, spacing) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTINTERP` reads it.
    fn interp_parsed(l: &str) -> InterpArgs {
        interp_args(l.strip_prefix("RD_POINTINTERP ").unwrap()).unwrap()
    }

    /// The dialog opens with blank values and COUNT chosen, above the
    /// project's points; and it only opens with points.
    #[test]
    fn point_interp_dialog_fill() {
        let d = interp_dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Interpolate Points", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("p1", String::new()),
                ("p2", String::new()),
                ("value", String::new()),
                ("offset", String::new()),
                ("desc", String::new()),
                ("newgroup", "Group 1".to_string()),
                ("n", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(choices, [("spacing", INTERP_SPACING.iter().map(|s| s.to_string()).collect(), 0), ("group", vec!["None".to_string(), "Edge".to_string(), "A new group (typed below)".to_string()], 0)]);
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("between two points"), "{info}");
        // One label for both spacings: a dialog doesn't update while open.
        let label = |d: &InterpDialog| {
            d.dialog()
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::Text { id, label, .. } if id == "value" => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&d), "Number of points, or distance (m):");
        assert_eq!(label(&InterpDialog { spacing: 1, ..interp_dialog() }), "Number of points, or distance (m):");

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("interpfill");
        assert!(InterpDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(InterpDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_interp_dialog_ok() {
        use civil_engine::points::Spacing;
        // COUNT, to the left, with a description, a group and a first number.
        let mut d = interp_dialog();
        let l = interp_line(
            &mut d,
            &[("p1", " 1 "), ("p2", "2"), ("value", "3"), ("offset", "L5"), ("desc", "Edge of Pavement"), ("group", "Edge Points"), ("n", "10")],
            0,
        );
        assert_eq!(l, "RD_POINTINTERP 1 2 COUNT=3 OFFSET=L5 D=Edge_of_Pavement GROUP=Edge_Points N=10");
        let a = interp_parsed(&l);
        assert_eq!((a.p1.as_str(), a.p2.as_str(), a.spacing, a.offset), ("1", "2", Spacing::Count(3), -5.0));
        assert_eq!((a.desc.as_str(), a.group.as_deref(), a.from), ("Edge of Pavement", Some("Edge_Points"), Some(10)));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // What RD_POINTINTERP then does: 3 points between N 1 and N 2, 5 m
        // left (right of a N-bound line is +E, so L5 is E -5), z linear.
        let (spots, no_z) = interp_spots(&renumber_store(), &a).unwrap();
        assert_eq!(no_z, None);
        assert_eq!(
            spots,
            vec![
                (civil_engine::Point::new(1.25, -5.0), Some(100.0)),
                (civil_engine::Point::new(1.5, -5.0), Some(100.0)),
                (civil_engine::Point::new(1.75, -5.0), Some(100.0))
            ]
        );

        // EVERY from 1 to 9: one at each multiple of 2.5, none on P2; the
        // optional fields omitted leave the line as written.
        let mut d = interp_dialog();
        let l = interp_line(&mut d, &[("p1", "1"), ("p2", "9"), ("value", "2.5")], 1);
        assert_eq!(l, "RD_POINTINTERP 1 9 EVERY=2.5");
        assert_eq!(interp_parsed(&l).spacing, Spacing::Every(2.5));
        let (spots, _) = interp_spots(&renumber_store(), &interp_parsed(&l)).unwrap();
        assert_eq!(spots.iter().map(|(p, _)| p.n).collect::<Vec<_>>(), [3.5, 6.0, 8.5]);

        // A right offset, as the typed form writes it.
        let mut d = interp_dialog();
        let l = interp_line(&mut d, &[("p1", "1"), ("p2", "2"), ("value", "1"), ("offset", "R2.5")], 0);
        assert_eq!(l, "RD_POINTINTERP 1 2 COUNT=1 OFFSET=R2.5");
        assert_eq!(interp_parsed(&l).offset, 2.5);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_interp_dialog_bad_and_cancel() {
        for (fields, spacing, want) in [
            (vec![("p2", "2"), ("value", "2")], 0, "Give two point numbers"),
            (vec![("p1", "1,2"), ("value", "2")], 0, "From point number '1,2': one point number"),
            (vec![("p1", "1"), ("p2", "2 3"), ("value", "2")], 0, "To point number '2 3': one point number"),
            (vec![("p1", "1-x"), ("p2", "2"), ("value", "2")], 0, "not a point number"),
            (vec![("p1", "7"), ("p2", "2"), ("value", "2")], 0, "There is no point 7"),
            (vec![("p1", "1"), ("p2", "2")], 0, "Give Number of points or Distance."),
            (vec![("p1", "1"), ("p2", "2"), ("value", "0")], 0, "needs a whole number more than 0"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2.5")], 0, "needs a whole number more than 0"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "1 2")], 0, "Number of points '1 2': one value"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "-2")], 1, "needs a distance more than 0"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "5")], 1, "Distance is too long"),
            (vec![("p1", "1"), ("p2", "1"), ("value", "2")], 0, "at the same spot"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("offset", "x")], 0, "not an offset"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("offset", "1 2")], 0, "Offset to the side '1 2': one value"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("desc", "Edge_Old")], 0, "can't hold an underscore"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("group", "Old_Ground")], 0, "can't hold an underscore"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("n", "0")], 0, "needs a point number"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("n", "a")], 0, "needs a point number"),
            (vec![("p1", "1"), ("p2", "2"), ("value", "2"), ("n", "1 2")], 0, "First point number '1 2': one value"),
        ] {
            let mut d = interp_dialog();
            assert!(matches!(interp_submit(&mut d, &fields, spacing), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "p1" => &d.p1,
                    "p2" => &d.p2,
                    "value" => &d.value,
                    "offset" => &d.offset,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    _ => &d.n,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!(d.spacing, spacing, "spacing kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // A group really named Old_Grp goes as GROUP=Old_Grp and reads back
        // to it; beside Old Grp, the spaced one's token would find it.
        let fields = [("p1", "1"), ("p2", "2"), ("value", "2")];
        let mut d = interp_dialog();
        d.store.groups.push(PointGroup { name: "Old_Grp".into(), points: vec![], ..Default::default() });
        let mut with = fields.to_vec();
        with.push(("group", "Old_Grp"));
        assert_eq!(interp_line(&mut d, &with, 0), "RD_POINTINTERP 1 2 COUNT=2 GROUP=Old_Grp");
        let mut d = interp_dialog();
        d.store.groups.push(PointGroup { name: "Old_Grp".into(), points: vec![], ..Default::default() });
        d.store.groups.push(PointGroup { name: "Old Grp".into(), points: vec![], ..Default::default() });
        let mut with = fields.to_vec();
        with.push(("group", "Old Grp"));
        assert!(matches!(interp_submit(&mut d, &with, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("read the description or group differently"), "{:?}", d.error);
        // Cancel: nothing dispatched.
        let mut d = interp_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn slope_dialog() -> PointSlopeDialog {
        PointSlopeDialog::new(renumber_store())
    }

    /// Submit every text field (those not in `fields` blank) and the
    /// target choice.
    fn slope_submit(d: &mut PointSlopeDialog, fields: &[(&str, &str)], target: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["p", "value", "dist", "slope", "every", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("target".to_string(), DialogValue::Choice { index: target, text: SLOPE_TARGET[target].into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn slope_line(d: &mut PointSlopeDialog, fields: &[(&str, &str)], target: usize) -> String {
        match slope_submit(d, fields, target) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTSLOPE` reads it.
    fn slope_parsed(l: &str) -> PointSlopeArgs {
        point_slope_args(l.strip_prefix("RD_POINTSLOPE ").unwrap()).unwrap()
    }

    /// The dialog opens with blank values and TO coordinates chosen, above
    /// the project's points; and it only opens with points.
    #[test]
    fn point_slope_dialog_fill() {
        let d = slope_dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: By Slope", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("p", String::new()),
                ("value", String::new()),
                ("dist", String::new()),
                ("slope", String::new()),
                ("every", String::new()),
                ("desc", String::new()),
                ("newgroup", "Group 1".to_string()),
                ("n", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(choices, [("target", SLOPE_TARGET.iter().map(|s| s.to_string()).collect(), 0), ("group", vec!["None".to_string(), "Edge".to_string(), "A new group (typed below)".to_string()], 0)]);
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("at a slope"), "{info}");
        // One label for all targets: a dialog doesn't update while open.
        let label = |d: &PointSlopeDialog| {
            d.dialog()
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::Text { id, label, .. } if id == "value" => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&d), "Coordinates x,y, point number, or azimuth (deg):");
        for target in 1..SLOPE_TARGET.len() {
            assert_eq!(label(&PointSlopeDialog { target, ..slope_dialog() }), "Coordinates x,y, point number, or azimuth (deg):");
        }

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("slopefill");
        assert!(PointSlopeDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointSlopeDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_slope_dialog_ok() {
        // TO coordinates are x,y: point 1 is N1 E0 z100, so (10,1) is 10 m
        // east; TO gives the distance, and a 10% slope rises 1 m.
        let mut d = slope_dialog();
        let l = slope_line(
            &mut d,
            &[("p", " 1 "), ("value", "10,1"), ("slope", "10"), ("desc", "Edge of Pavement"), ("group", "Edge Points"), ("n", "10")],
            0,
        );
        assert_eq!(l, "RD_POINTSLOPE 1 TO=10,1 SLOPE=10 D=Edge_of_Pavement GROUP=Edge_Points N=10");
        let a = slope_parsed(&l);
        assert_eq!((a.p.as_str(), a.to.as_deref(), a.dir, a.dist, a.slope), ("1", Some("10,1"), None, None, 0.1));
        assert_eq!((a.desc.as_str(), a.group.as_deref(), a.from), ("Edge of Pavement", Some("Edge_Points"), Some(10)));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // East is exactly 90°: cos(π/2) is not exactly 0, so compare near.
        let near = |spots: &[(Point, f64)], want: [(f64, f64, f64); 1]| {
            assert_eq!(spots.len(), want.len());
            for ((at, z), (n, e, z0)) in spots.iter().zip(want) {
                assert!((at.n - n).abs() < 1e-9 && (at.e - e).abs() < 1e-9 && (z - z0).abs() < 1e-9, "{at:?} z {z}, wanted {n},{e} z {z0}");
            }
        };
        near(&point_slope_spots(&renumber_store(), &a).unwrap(), [(1.0, 10.0, 101.0)]);

        // DIR is an azimuth and needs DIST: 5 m east, 2% down from z100.
        let mut d = slope_dialog();
        let l = slope_line(&mut d, &[("p", "1"), ("value", "90"), ("dist", "5"), ("slope", "-2")], 2);
        assert_eq!(l, "RD_POINTSLOPE 1 DIR=90 DIST=5 SLOPE=-2");
        near(&point_slope_spots(&renumber_store(), &slope_parsed(&l)).unwrap(), [(1.0, 5.0, 99.9)]);

        // TO point 2 is 1 m north; DIST overrides it, EVERY spaces the
        // points, and 2:1 rises 0.5 m per metre.
        let mut d = slope_dialog();
        let l = slope_line(&mut d, &[("p", "1"), ("value", "2"), ("dist", "2"), ("slope", "2:1"), ("every", "0.5")], 1);
        assert_eq!(l, "RD_POINTSLOPE 1 TO=2 DIST=2 SLOPE=2:1 EVERY=0.5");
        let spots = point_slope_spots(&renumber_store(), &slope_parsed(&l)).unwrap();
        assert_eq!(
            spots.iter().map(|(p, z)| (p.n, p.e, *z)).collect::<Vec<_>>(),
            [(1.5, 0.0, 100.25), (2.0, 0.0, 100.5), (2.5, 0.0, 100.75), (3.0, 0.0, 101.0)]
        );
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_slope_dialog_bad_and_cancel() {
        for (fields, target, want) in [
            (vec![], 0, "Give one point number"),
            (vec![("p", "1 2")], 0, "From point number '1 2': one value"),
            (vec![("p", "7"), ("value", "1,10"), ("slope", "2")], 0, "There is no point 7"),
            (vec![("p", "1"), ("slope", "2")], 0, "Give Direction or Azimuth."),
            (vec![("p", "1"), ("value", "90"), ("slope", "2")], 2, "Azimuth needs Distance"),
            (vec![("p", "1"), ("value", "1,10")], 0, "Give Slope."),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "x")], 0, "give a grade"),
            (vec![("p", "1"), ("value", "1 10"), ("slope", "2")], 0, "Direction '1 10': one value"),
            (vec![("p", "1"), ("value", "10"), ("slope", "2")], 0, "coordinates are x,y"),
            (vec![("p", "1"), ("value", "1,2,3"), ("slope", "2")], 0, "Direction '1,2,3': bad point (give it as x,y)"),
            (vec![("p", "1"), ("value", "1,x"), ("slope", "2")], 0, "Direction '1,x': bad point (give it as x,y)"),
            (vec![("p", "1"), ("value", "99"), ("slope", "2")], 1, "There is no point 99"),
            (vec![("p", "1"), ("value", "1,2"), ("slope", "2")], 1, "Direction '1,2': one point number"),
            (vec![("p", "1"), ("value", "0,1"), ("slope", "2")], 0, "at point 1 itself"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("dist", "0")], 0, "needs a distance more than 0"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("every", "-1")], 0, "needs a distance more than 0"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("desc", "Edge_Old")], 0, "can't hold an underscore"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("group", "Old_Ground")], 0, "can't hold an underscore"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("n", "0")], 0, "needs a point number"),
            (vec![("p", "1"), ("value", "1,10"), ("slope", "2"), ("n", "1 2")], 0, "First point number '1 2': one value"),
        ] {
            let mut d = slope_dialog();
            assert!(matches!(slope_submit(&mut d, &fields, target), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "p" => &d.p,
                    "value" => &d.value,
                    "dist" => &d.dist,
                    "slope" => &d.slope,
                    "every" => &d.every,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    _ => &d.n,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!(d.target, target, "target kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // A start point with no elevation is refused, with the values kept.
        let mut store = renumber_store();
        store.points[0].elevation = None;
        let mut d = PointSlopeDialog::new(store);
        let fields = [("p", "1"), ("value", "1,10"), ("slope", "2")];
        assert!(matches!(slope_submit(&mut d, &fields, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no elevation"), "{:?}", d.error);
        assert_eq!(d.value, "1,10");
        // Cancel: nothing dispatched.
        let mut d = slope_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn int_dialog() -> PointIntDialog {
        PointIntDialog::new(renumber_store())
    }

    /// Submit every text field (those not in `fields` blank) and the
    /// method and pick choices.
    fn int_submit(d: &mut PointIntDialog, fields: &[(&str, &str)], method: usize, pick: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["leg1", "leg2", "near", "z", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("method".to_string(), DialogValue::Choice { index: method, text: INT_METHOD[method].into() });
        v.insert("pick".to_string(), DialogValue::Choice { index: pick, text: INT_PICK[pick].into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn int_line(d: &mut PointIntDialog, fields: &[(&str, &str)], method: usize, pick: usize) -> String {
        match int_submit(d, fields, method, pick) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_POINTINT` reads it.
    fn int_parsed(l: &str) -> PointIntArgs {
        point_int_args(l.strip_prefix("RD_POINTINT ").unwrap()).unwrap()
    }

    /// The dialog opens with blank values, DIRDIR and Both chosen, above
    /// the project's points; and it only opens with points.
    #[test]
    fn point_int_dialog_fill() {
        let d = int_dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: At Intersections", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("leg1", String::new()),
                ("leg2", String::new()),
                ("near", String::new()),
                ("z", String::new()),
                ("desc", String::new()),
                ("newgroup", "Group 1".to_string()),
                ("n", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("method", INT_METHOD_WORDS.iter().map(|s| s.to_string()).collect(), 0),
                ("pick", INT_PICK.iter().map(|s| s.to_string()).collect(), 0),
                ("group", vec!["None".to_string(), "Edge".to_string(), "A new group (typed below)".to_string()], 0)
            ]
        );
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("two legs cross") && info.contains("offset"), "{info}");
        // One label per leg for all methods: a dialog doesn't update while
        // open.
        let label = |d: &PointIntDialog, id: &str| {
            d.dialog()
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::Text { id: i, label, .. } if i.as_str() == id => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&d, "leg1"), "Leg 1 (start : azimuth or radius [: offset]):");
        assert_eq!(label(&d, "leg2"), "Leg 2 (start : azimuth or radius [: offset]):");
        for method in 1..INT_METHOD.len() {
            assert_eq!(label(&PointIntDialog { method, ..int_dialog() }, "leg1"), label(&d, "leg1"));
            assert_eq!(label(&PointIntDialog { method, ..int_dialog() }, "leg2"), label(&d, "leg2"));
        }

        // No points: no dialog (the command says so); one is enough, and
        // its one number is shown alone.
        let p = crate::project::tests::temp_project("intfill");
        assert!(PointIntDialog::from_project(&p).unwrap().is_none());
        let mut one = renumber_store();
        one.points.truncate(1);
        p.save_points(&one).unwrap();
        assert!(PointIntDialog::from_project(&p).unwrap().is_some());
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_int_dialog_ok() {
        // Points 1-4 and 9 sit at N 1-4 and 9, E 0. DIRDIR from point 1 at
        // 45° and point 2 at 135° crosses at (N 1.5, E 0.5).
        let mut d = int_dialog();
        let l = int_line(
            &mut d,
            &[("leg1", " 1:45 "), ("leg2", "2:135"), ("z", "101"), ("desc", "Edge of Pavement"), ("group", "Edge Points"), ("n", "10")],
            0,
            0,
        );
        assert_eq!(l, "RD_POINTINT DIRDIR=1:45,2:135 Z=101 D=Edge_of_Pavement GROUP=Edge_Points N=10");
        let a = int_parsed(&l);
        assert_eq!(a.kind, "DIRDIR");
        assert_eq!(a.legs, [(LegBase::Number(1), 45.0, 0.0), (LegBase::Number(2), 135.0, 0.0)]);
        assert_eq!(
            (a.pick, a.z, a.desc.as_str(), a.group.as_deref(), a.from),
            (civil_engine::points::IntPick::Both, Some(101.0), "Edge of Pavement", Some("Edge_Points"), Some(10))
        );
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let near = |pts: Vec<Point>, want: &[(f64, f64)]| {
            assert_eq!(pts.len(), want.len());
            for (at, (n, e)) in pts.iter().zip(want) {
                assert!((at.n - n).abs() < 1e-9 && (at.e - e).abs() < 1e-9, "{at:?}, wanted {n},{e}");
            }
        };
        near(point_int_spots(&renumber_store(), &a).unwrap(), &[(1.5, 0.5)]);

        // DISTDIST: circles of 2 m about points 1 and 2 meet at (1.5,
        // ±1.9365); PICK Near keeps the one nearer (3,3).
        let mut d = int_dialog();
        let l = int_line(&mut d, &[("leg1", "1:2"), ("leg2", "2:2"), ("near", "3,3")], 1, 3);
        assert_eq!(l, "RD_POINTINT DISTDIST=1:2,2:2 PICK=NEAR:3,3");
        let a = int_parsed(&l);
        assert_eq!(a.pick, civil_engine::points::IntPick::Near(Point::new(3.0, 3.0)));
        near(point_int_spots(&renumber_store(), &a).unwrap(), &[(1.5, 1.9364916731037085)]);

        // DIRDIST with a right offset on the direction: the line runs east
        // from point 1 moved 0.5 m right (N 0.5); the 2 m circle about
        // point 2 crosses it at (0.5, ±1.3229), and PICK Right keeps the
        // one right of point 1 → point 2 (+e).
        let mut d = int_dialog();
        let l = int_line(&mut d, &[("leg1", "1:90:R0.5"), ("leg2", "2:2")], 2, 2);
        assert_eq!(l, "RD_POINTINT DIRDIST=1:90:R0.5,2:2 PICK=RIGHT");
        near(point_int_spots(&renumber_store(), &int_parsed(&l)).unwrap(), &[(0.5, 1.3228756555322954)]);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_int_dialog_bad_and_cancel() {
        for (fields, method, pick, want) in [
            (vec![], 0, 0, "Leg 1 is blank"),
            (vec![("leg1", "1:45")], 0, 0, "Leg 2 is blank"),
            (vec![("leg1", "x:45"), ("leg2", "2:135")], 0, 0, "not a point number"),
            (vec![("leg1", "1:x"), ("leg2", "2:135")], 0, 0, "is not a number"),
            (vec![("leg1", "1 :45"), ("leg2", "2:135")], 0, 0, "one value"),
            (vec![("leg1", "7:45"), ("leg2", "2:135")], 0, 0, "There is no point 7"),
            (vec![("leg1", "1:0"), ("leg2", "2:0")], 0, 0, "parallel"),
            (vec![("leg1", "1:1"), ("leg2", "9:1")], 1, 0, "don't meet"),
            (vec![("leg1", "1:0"), ("leg2", "2:2")], 1, 0, "more than 0"),
            (vec![("leg1", "1:90"), ("leg2", "2:0.5")], 2, 0, "don't meet"),
            (vec![("leg1", "1:45"), ("leg2", "2:135")], 0, 3, "Near needs a location"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("near", "1, 2")], 0, 3, "one value"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("near", "x")], 0, 3, "give NEAR"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("z", "x")], 0, 0, "needs an elevation"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("desc", "Edge_Old")], 0, 0, "can't hold an underscore"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("group", "Old_Ground")], 0, 0, "can't hold an underscore"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("n", "0")], 0, 0, "needs a point number"),
            (vec![("leg1", "1:45"), ("leg2", "2:135"), ("n", "1 2")], 0, 0, "one value"),
        ] {
            let mut d = int_dialog();
            assert!(matches!(int_submit(&mut d, &fields, method, pick), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "leg1" => &d.leg1,
                    "leg2" => &d.leg2,
                    "near" => &d.near,
                    "z" => &d.z,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    _ => &d.n,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!((d.method, d.pick), (method, pick), "choices kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            // The check runs on a copy: the points it checks are as they were.
            assert_eq!(d.store.points.iter().map(|q| q.number).collect::<Vec<_>>(), [1, 2, 3, 4, 9]);
        }
        // Cancel: nothing dispatched.
        let mut d = int_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// An alignment named `name`, north from N0 E0 for `length` metres.
    fn align_line(name: &str, length: f64) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(length, 0.0), None)];
        AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// A flat surface at z 1 over N 0-400 and E -100-100.
    fn align_surface(name: &str) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let pts: Vec<_> = [(0.0, -100.0), (0.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// A dialog on a project with Main Road (300 m north) and Side (100 m),
    /// surface EG and layout profile FG on Main Road.
    fn align_dialog() -> PointAlignDialog {
        use civil_engine::profile::{Pvi, ProfileData, Source};
        let p = crate::project::tests::temp_project("aligndialog");
        p.save_alignment(&align_line("Main Road", 300.0)).unwrap();
        p.save_alignment(&align_line("Side", 100.0)).unwrap();
        p.save_surface(&align_surface("EG")).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(300.0, 10.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&fg).unwrap();
        PointAlignDialog::from_project(&p).unwrap()
    }

    /// Submit every text field (those not in `fields` blank) and the three
    /// choices.
    fn align_submit(d: &mut PointAlignDialog, fields: &[(&str, &str)], align: usize, placement: usize, elev: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["value", "offset", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        // `elev` is the kind (0 none, 1 a surface, 2 a profile) and the
        // `elev_name` entry its name: the row of the list that holds them.
        let name = fields.iter().find(|(i, _)| *i == "elev_name").map_or("", |(_, t)| *t);
        let elev = d
            .sources
            .iter()
            .position(|s| match (elev, s) {
                (0, ElevSource::None) => true,
                (1, ElevSource::Surface(n)) => n == name,
                (2, ElevSource::Profile { name: n, .. }) => n == name,
                _ => false,
            })
            .unwrap_or_else(|| panic!("no row for {elev} '{name}' in {:?}", d.sources));
        v.insert("align".to_string(), DialogValue::Choice { index: align, text: d.aligns[align].clone() });
        v.insert("placement".to_string(), DialogValue::Choice { index: placement, text: ALIGN_PLACEMENT[placement].into() });
        v.insert("elev".to_string(), DialogValue::Choice { index: elev, text: d.sources[elev].label(d.aligns.len() > 1) });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn align_dispatch(d: &mut PointAlignDialog, fields: &[(&str, &str)], align: usize, placement: usize, elev: usize) -> String {
        match align_submit(d, fields, align, placement, elev) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// The line as the typed `RD_POINTALIGN` reads it.
    fn align_parsed(l: &str) -> PointAlignArgs {
        point_align_args(l.strip_prefix("RD_POINTALIGN ").unwrap()).unwrap()
    }

    /// The plan `a` makes on the dialog's project.
    fn align_plan_of(d: &PointAlignDialog, a: &PointAlignArgs) -> PointAlignPlan {
        let data = d.project.alignment(&a.align).unwrap();
        let al = Alignment::new(&data).unwrap();
        let stored = al.name.clone().unwrap();
        point_align_plan(&d.project, &al, &stored, a).unwrap()
    }

    /// The typed parser reads the forms the dialog writes, keeps `#hex`
    /// picks, and refuses what the command refused before.
    #[test]
    fn point_align_args_read_typed_lines() {
        let a = point_align_args("Main Road GEOM").unwrap();
        assert_eq!((a.align.as_str(), a.hex.as_deref(), a.placement), ("Main Road", None, AlignPlacement::Geom));
        assert_eq!((a.offsets.as_slice(), a.desc, a.group, a.from, a.surf, a.prof), (&[0.0][..], None, None, None, None, None));
        let a = point_align_args("Main Road EVERY=50 OFFSET=5,-5,L2 D=Edge_of_Pavement GROUP=Edge_Points N=10 SURF=EG").unwrap();
        assert_eq!(a.placement, AlignPlacement::Every(50.0));
        assert_eq!(a.offsets, [5.0, -5.0, -2.0]);
        assert_eq!((a.desc.as_deref(), a.group.as_deref(), a.from, a.surf.as_deref(), a.prof.as_deref()), (Some("Edge of Pavement"), Some("Edge_Points"), Some(10), Some("EG"), None));
        assert_eq!(point_align_args("Main Road DIVIDE=4").unwrap().placement, AlignPlacement::Divide(4));
        assert_eq!(point_align_args("Main Road AT=0+050,0+150").unwrap().placement, AlignPlacement::At("0+050,0+150".into()));
        // A picked alignment: the name is empty and the handle kept.
        let a = point_align_args("#1A GEOM").unwrap();
        assert_eq!((a.align.as_str(), a.hex.as_deref()), ("", Some("1A")));
        for (bad, want) in [
            ("Main Road", "Give GEOM"),
            ("Main Road GEOM EVERY=5", "Give one of"),
            ("Main Road EVERY=5 DIVIDE=2", "Give one of"),
            ("Main Road EVERY=x", "needs a distance"),
            ("Main Road DIVIDE=1.5", "needs a whole number"),
            ("Main Road GEOM OFFSET=Q5", "is not an offset"),
            ("Main Road GEOM OFFSET=,", "needs one or more"),
            ("Main Road GEOM N=0", "needs a point number"),
            ("Main Road GEOM SURF=EG PROFILE=FG", "not both"),
            ("Main Road GEOM WAT=1", "Unknown option 'WAT'"),
            ("GEOM", "Give the alignment name"),
        ] {
            let e = point_align_args(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    /// The dialog opens with the first alignment and GEOM chosen, blank
    /// values, the surfaces and the chosen alignment's profiles shown; and
    /// it only opens with alignments.
    #[test]
    fn point_align_dialog_fill() {
        let d = align_dialog();
        assert_eq!((d.aligns.as_slice(), d.align, d.placement, d.elev), (&["Main Road".to_string(), "Side".to_string()][..], 0, 0, 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: Along Alignment", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("value", String::new()),
                ("offset", String::new()),
                ("desc", String::new()),
                ("newgroup", "Group 1".to_string()),
                ("n", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("align", vec!["Main Road".to_string(), "Side".to_string()], 0),
                ("placement", ALIGN_PLACEMENT.iter().map(|s| s.to_string()).collect(), 0),
                ("group", vec!["None".to_string(), "A new group (typed below)".to_string()], 0),
                // The pick list: the surfaces and every alignment's profiles,
                // a profile with its alignment when there are several.
                ("elev", vec!["None".to_string(), "Surface: EG".to_string(), "Profile: FG (of Main Road)".to_string()], 0)
            ]
        );
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '") && !info.contains("Surfaces:"), "no recital of the project: {info}");
        assert!(info.contains("one per station per offset"), "{info}");
        // Another alignment's profiles replace them.
        // One label for all placements: a dialog doesn't update while open.
        let label = |d: &PointAlignDialog| {
            d.dialog()
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::Text { id, label, .. } if id == "value" => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&d), "Distance (m), number of parts, or stations:");
        for placement in 1..ALIGN_PLACEMENT.len() {
            assert_eq!(label(&PointAlignDialog { placement, ..align_dialog() }), label(&d));
        }

        // No alignments: no dialog (the command says so); one is enough.
        let p = crate::project::tests::temp_project("alignfill");
        assert!(PointAlignDialog::from_project(&p).is_none());
        p.save_alignment(&align_line("Only", 100.0)).unwrap();
        let d = PointAlignDialog::from_project(&p).unwrap();
        assert_eq!(d.aligns, ["Only"]);
    }

    /// Names really spelled with `_` (a surface, a profile, a point group)
    /// go as they are and read back to themselves.
    #[test]
    fn point_align_dialog_underscore_names() {
        use civil_engine::profile::{Pvi, ProfileData, Source};
        let p = crate::project::tests::temp_project("alignunderscore");
        p.save_alignment(&align_line("Main Road", 300.0)).unwrap();
        p.save_surface(&align_surface("Old_Ground")).unwrap();
        let prof = ProfileData {
            name: "Old_Prof".into(),
            alignment: "Main Road".into(),
            desc: None,
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(300.0, 10.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        p.save_profile(&prof).unwrap();
        let mut store = civil_engine::points::PointStore::default();
        store.groups.push(PointGroup { name: "Old_Grp".into(), points: vec![], ..Default::default() });
        p.save_points(&store).unwrap();
        let mut d = PointAlignDialog::from_project(&p).unwrap();
        assert_eq!(
            align_dispatch(&mut d, &[("value", "100"), ("group", "Old_Grp"), ("elev_name", "Old_Ground")], 0, 1, 1),
            "RD_POINTALIGN Main Road EVERY=100 SURF=Old_Ground GROUP=Old_Grp"
        );
        let mut d = PointAlignDialog::from_project(&p).unwrap();
        assert_eq!(
            align_dispatch(&mut d, &[("value", "100"), ("elev_name", "Old_Prof")], 0, 1, 2),
            "RD_POINTALIGN Main Road EVERY=100 PROFILE=Old_Prof"
        );
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and the command's own steps apply it.
    #[test]
    fn point_align_dialog_ok() {
        // GEOM on Main Road: the start and end. Offsets 5 and -5 go right
        // and left of the northbound line; the value field is ignored.
        let mut d = align_dialog();
        let l = align_dispatch(
            &mut d,
            &[("value", "ignored"), ("offset", "5,-5"), ("desc", "Edge of Pavement"), ("group", "Edge Points"), ("n", "10")],
            0,
            0,
            0,
        );
        assert_eq!(l, "RD_POINTALIGN Main Road GEOM OFFSET=5,-5 D=Edge_of_Pavement GROUP=Edge_Points N=10");
        let a = align_parsed(&l);
        assert_eq!((a.align.as_str(), &a.placement, a.offsets.as_slice()), ("Main Road", &AlignPlacement::Geom, &[5.0, -5.0][..]));
        assert_eq!(
            (a.desc.as_deref(), a.group.as_deref(), a.from, a.surf.as_deref(), a.prof.as_deref()),
            (Some("Edge of Pavement"), Some("Edge_Points"), Some(10), None, None)
        );
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let plan = align_plan_of(&d, &a);
        assert_eq!(plan.at.len(), 2, "BEG and END");
        let placed = crate::pointalign::place(&Alignment::new(&d.project.alignment("Main Road").unwrap()).unwrap(), &plan.at, &a.offsets, a.desc.as_deref()).unwrap();
        let got = placed.iter().map(|q| (q.at.n, q.at.e)).collect::<Vec<_>>();
        for (got, want) in got.iter().zip([(0.0, 5.0), (0.0, -5.0), (300.0, 5.0), (300.0, -5.0)]) {
            assert!((got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9, "{got:?}, wanted {want:?}");
        }

        // EVERY 100 m with the surface's elevation: the start, the
        // multiples and the end, all on EG at z 1.
        let mut d = align_dialog();
        let l = align_dispatch(&mut d, &[("value", "100"), ("n", "20"), ("elev_name", "EG")], 0, 1, 1);
        assert_eq!(l, "RD_POINTALIGN Main Road EVERY=100 SURF=EG N=20");
        let a = align_parsed(&l);
        assert_eq!((&a.placement, a.surf.as_deref()), (&AlignPlacement::Every(100.0), Some("EG")));
        let plan = align_plan_of(&d, &a);
        let al = Alignment::new(&d.project.alignment("Main Road").unwrap()).unwrap();
        let placed = crate::pointalign::place(&al, &plan.at, &a.offsets, a.desc.as_deref()).unwrap();
        assert_eq!(placed.iter().map(|q| q.at.n).collect::<Vec<_>>(), [0.0, 100.0, 200.0, 300.0]);
        let surface = plan.surface.unwrap();
        assert!(placed.iter().all(|q| surface.tin.elevation_at(q.at) == Some(1.0)));

        // AT stations with a profile and an offset: z = the profile's 10.
        let mut d = align_dialog();
        let l = align_dispatch(&mut d, &[("value", "0+050,0+150"), ("offset", "3"), ("elev_name", "FG")], 0, 3, 2);
        assert_eq!(l, "RD_POINTALIGN Main Road AT=0+050,0+150 OFFSET=3 PROFILE=FG");
        let a = align_parsed(&l);
        assert_eq!((&a.placement, a.prof.as_deref()), (&AlignPlacement::At("0+050,0+150".into()), Some("FG")));
        let plan = align_plan_of(&d, &a);
        let al = Alignment::new(&d.project.alignment("Main Road").unwrap()).unwrap();
        let placed = crate::pointalign::place(&al, &plan.at, &a.offsets, a.desc.as_deref()).unwrap();
        assert_eq!(placed.iter().map(|q| (q.at.n, q.at.e, q.station)).collect::<Vec<_>>(), [(50.0, 3.0, 50.0), (150.0, 3.0, 150.0)]);
        let profile = plan.profile.unwrap();
        assert_eq!(placed.iter().map(|q| profile.elevation_at(q.internal)).collect::<Vec<_>>(), [Some(10.0), Some(10.0)]);

        // A different alignment choice goes on the line; a coordinate name.
        let mut d = align_dialog();
        let l = align_dispatch(&mut d, &[("value", "10")], 1, 2, 0);
        assert_eq!(l, "RD_POINTALIGN Side DIVIDE=10");
        assert_eq!(align_parsed(&l).align, "Side");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_align_dialog_bad_and_cancel() {
        for (fields, align, placement, elev, want) in [
            (vec![], 0, 1, 0, "Distance: needs a distance"),
            (vec![("value", "x")], 0, 1, 0, "needs a distance"),
            (vec![("value", "-5")], 0, 1, 0, "positive distance"),
            (vec![], 0, 2, 0, "needs a whole number"),
            (vec![("value", "0")], 0, 2, 0, "needs 1 to 1000000 parts"),
            (vec![], 0, 3, 0, "Stations needs one or more stations"),
            (vec![("value", "0+999")], 0, 3, 0, "not on"),
            // A profile of another alignment than the chosen one.
            (vec![("value", "0+050"), ("elev_name", "FG")], 1, 3, 2, "Profile 'FG' is a profile of 'Main Road', not of 'Side'"),
            (vec![("value", "0+050"), ("offset", "5 x")], 0, 3, 0, "one value"),
            (vec![("value", "0+050"), ("offset", "Q5")], 0, 3, 0, "is not an offset"),
            (vec![("value", "0+050"), ("desc", "Edge_Old")], 0, 3, 0, "can't hold an underscore"),
            (vec![("value", "0+050"), ("group", "Old_Ground")], 0, 3, 0, "can't hold an underscore"),
            (vec![("value", "0+050"), ("n", "0")], 0, 3, 0, "needs a point number"),
            (vec![("value", "0+050"), ("n", "1 2")], 0, 3, 0, "one value"),
        ] {
            let mut d = align_dialog();
            assert!(matches!(align_submit(&mut d, &fields, align, placement, elev), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "value" => &d.value,
                    "offset" => &d.offset,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    "n" => &d.n,
                    _ => continue,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            let kind = match &d.sources[d.elev] {
                ElevSource::None => 0,
                ElevSource::Surface(_) => 1,
                ElevSource::Profile { .. } => 2,
            };
            assert_eq!((d.align, d.placement, kind), (align, placement, elev), "choices kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // Alignment names the typed line can't carry: a `=` word reads as
        // an option and a GEOM word is taken out; both reopen with the name.
        for name in ["A=1", "Site GEOM", "Two  Spaces"] {
            let p = crate::project::tests::temp_project("alignbadname");
            p.save_alignment(&align_line(name, 100.0)).unwrap();
            let mut d = PointAlignDialog::from_project(&p).unwrap();
            assert!(matches!(align_submit(&mut d, &[("value", "50")], 0, 1, 0), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().contains(&format!("can't name '{name}'")), "{name}: {:?}", d.error);
        }
        // Cancel: nothing dispatched.
        let mut d = align_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A dialog on a project with surfaces EG and Ground.
    fn surf_dialog() -> PointSurfDialog {
        let p = crate::project::tests::temp_project("surfdialog");
        p.save_surface(&align_surface("EG")).unwrap();
        p.save_surface(&align_surface("Ground")).unwrap();
        PointSurfDialog::from_project(&p).unwrap()
    }

    /// Submit every text field (those not in `fields` blank) and the two
    /// choices.
    fn surf_submit(d: &mut PointSurfDialog, fields: &[(&str, &str)], surface: usize, layout: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["value", "angle", "every", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() });
        v.insert("layout".to_string(), DialogValue::Choice { index: layout, text: SURF_LAYOUT[layout].into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn surf_dispatch(d: &mut PointSurfDialog, fields: &[(&str, &str)], surface: usize, layout: usize) -> String {
        match surf_submit(d, fields, surface, layout) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// OK must not dispatch a POLY: a Dispatch may not lead into the pick, or
    /// the host's Enter would cancel it. It opens the object pick, then one
    /// dispatch.
    fn surf_pick(d: &mut PointSurfDialog, fields: &[(&str, &str)], surface: usize, handle: u64) -> String {
        let step = surf_submit(d, fields, surface, 1);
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

    /// The line as the typed `RD_POINTSURF` reads it.
    fn surf_parsed(l: &str) -> PointSurfArgs {
        point_surf_args(l.strip_prefix("RD_POINTSURF ").unwrap()).unwrap()
    }

    /// The typed parser reads the forms the dialog writes and keeps `#hex`
    /// picks; EVERY alone is allowed so its pick can ask for the polyline.
    #[test]
    fn point_surf_args_read_typed_lines() {
        let a = point_surf_args("EG GRID=10").unwrap();
        assert_eq!((a.surface.as_str(), a.grid, a.angle, a.bound, a.poly, a.every), ("EG", Some((10.0, 10.0)), None, None, None, None));
        assert_eq!((a.hex.as_deref(), a.desc.as_str(), a.group, a.from), (None, "", None, None));
        let a = point_surf_args("Main Surface GRID=10,20 ANGLE=30 BOUND=1A D=Edge_of_Pavement GROUP=Edge_Points N=10").unwrap();
        assert_eq!((a.surface.as_str(), a.grid, a.angle, a.bound.as_deref(), a.poly, a.every), ("Main Surface", Some((10.0, 20.0)), Some(30.0), Some("1A"), None, None));
        assert_eq!((a.desc.as_str(), a.group.as_deref(), a.from), ("Edge of Pavement", Some("Edge_Points"), Some(10)));
        let a = point_surf_args("EG POLY=1A EVERY=5").unwrap();
        assert_eq!((a.poly.as_deref(), a.every), (Some("1A"), Some(5.0)));
        // EVERY alone: the command asks for the polyline it applies to.
        let a = point_surf_args("EG EVERY=10").unwrap();
        assert_eq!((a.grid, a.poly, a.hex.as_deref(), a.every), (None, None, None, Some(10.0)));
        // A pick fills POLY (the command fills BOUND when gridding).
        let a = point_surf_args("#1A EVERY=5").unwrap();
        assert_eq!((a.surface.as_str(), a.hex.as_deref(), a.poly, a.every), ("", Some("1A"), None, Some(5.0)));
        let a = point_surf_args("EG GRID=5 #1A").unwrap();
        assert_eq!((a.hex.as_deref(), a.grid, a.bound), (Some("1A"), Some((5.0, 5.0)), None));
        // A blank line names the only surface and picks.
        let a = point_surf_args("").unwrap();
        assert_eq!((a.surface.as_str(), a.grid, a.poly, a.hex.as_deref()), ("", None, None, None));
        for (bad, want) in [
            ("EG GRID=0", "more than 0"),
            ("EG GRID=-5", "more than 0"),
            ("EG GRID=5,0", "more than 0"),
            ("EG GRID=x", "needs a number"),
            ("EG GRID=5,6,7", "give <dx>"),
            ("EG GRID=5 ANGLE=x", "needs a number"),
            ("EG POLY=1A EVERY=x", "needs a number"),
            ("EG POLY=1A EVERY=0", "distance more than 0"),
            ("EG GRID=5 EVERY=5", "goes with POLY"),
            ("EG GRID=5 POLY=1A", "not both"),
            ("EG BOUND=1A", "go with GRID"),
            ("EG ANGLE=5", "go with GRID"),
            ("EG POLY=1A #1B", "both given"),
            ("EG GRID=5 BOUND=1A #1B", "both given"),
            ("EG GRID=5 N=0", "needs a point number"),
            ("EG GRID=5 WAT=1", "Unknown option 'WAT'"),
        ] {
            let e = point_surf_args(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    /// A dialog on a project with surfaces EG and Old Ground.
    fn add_dialog() -> PointAddDialog {
        let p = crate::project::tests::temp_project("adddialog");
        p.save_surface(&align_surface("EG")).unwrap();
        p.save_surface(&align_surface("Old Ground")).unwrap();
        PointAddDialog::from_project(&p)
    }

    /// Submit every text field (those not in `fields` blank) and the surface
    /// choice (0 is none).
    fn add_submit(d: &mut PointAddDialog, fields: &[(&str, &str)], surface: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["z", "desc", "n", "group"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        let text = if surface == 0 { "(none)".to_string() } else { d.surfaces[surface - 1].clone() };
        v.insert("surface".to_string(), DialogValue::Choice { index: surface, text });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK must not dispatch: a Dispatch may not lead into the pick, or the
    /// host's Enter would cancel it. It opens the location pick, takes the
    /// clicks and dispatches the typed `AT=` form once.
    fn add_pick(d: &mut PointAddDialog, fields: &[(&str, &str)], surface: usize, clicks: &[[f64; 3]]) -> String {
        let step = add_submit(d, fields, surface);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the clicks: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK: {:?}", d.error);
        for pt in clicks {
            assert!(matches!(d.on_point(*pt), CommandStep::NeedPoint));
        }
        match d.on_enter() {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the clicks, got {other:?}"),
        }
    }

    /// The dialog opens with blank values and no surface, shows the project's
    /// surfaces after "(none)", and offers Pick Locations.
    #[test]
    fn point_add_dialog_fill() {
        let d = add_dialog();
        assert_eq!(d.surfaces, ["EG".to_string(), "Old Ground".to_string()]);
        assert_eq!((d.surface, d.z.as_str(), d.desc.as_str(), d.n.as_str(), d.group.as_str()), (0, "", "", "", ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: Pick on Screen", "Pick Locations"));
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(choices, [("group", vec!["None".to_string(), "A new group (typed below)".to_string()], 0), ("surface", vec!["(none)".to_string(), "EG".to_string(), "Old Ground".to_string()], 0)]);
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("Pick Locations") && info.contains("Enter"), "{info}");
        // No surfaces at all still opens, with just "(none)".
        let p = crate::project::tests::temp_project("adddialogbare");
        let d = PointAddDialog::from_project(&p);
        let options = d
            .modal_dialog()
            .unwrap()
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, .. } if id == "surface" => Some(options.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(options, ["(none)".to_string()]);
    }

    /// OK keeps the values and takes the clicks; Enter then dispatches the
    /// typed `AT=` form once, and the typed parser reads it back as given.
    #[test]
    fn point_add_dialog_ok() {
        // Z, a description with spaces, the first number and a group with
        // spaces.
        let mut d = add_dialog();
        let line = add_pick(&mut d, &[("z", " 12.5 "), ("desc", " Edge of Pavement "), ("n", "10"), ("group", " Edge Points ")], 0, &[[100.0, 200.0, 0.0], [101.0, 202.0, 3.0]]);
        assert_eq!(line, "RD_POINTADD AT=100,200,0;101,202,3 Z=12.5 D=Edge_of_Pavement N=10 GROUP=Edge_Points");
        let a = point_add_args(line.strip_prefix("RD_POINTADD ").unwrap()).unwrap();
        assert_eq!((a.z, a.desc.as_str(), a.from, a.group.as_deref(), a.surf.as_deref()), (Some(12.5), "Edge of Pavement", Some(10), Some("Edge_Points"), None));
        assert_eq!(a.at.as_deref(), Some("100,200,0;101,202,3"));
        // A surface instead of Z, with a space in its name.
        let mut d = add_dialog();
        let line = add_pick(&mut d, &[], 2, &[[5.0, 6.0, 0.0]]);
        assert_eq!(line, "RD_POINTADD AT=5,6,0 SURF=Old_Ground");
        let a = point_add_args(line.strip_prefix("RD_POINTADD ").unwrap()).unwrap();
        assert_eq!((a.z, a.surf.as_deref()), (None, Some("Old_Ground")));
        // Defaults: no options; the clicks carry their own z.
        let mut d = add_dialog();
        let line = add_pick(&mut d, &[], 0, &[[1.0, 2.0, 3.0]]);
        assert_eq!(line, "RD_POINTADD AT=1,2,3");
        let a = point_add_args(line.strip_prefix("RD_POINTADD ").unwrap()).unwrap();
        assert_eq!((a.z, a.desc.as_str(), a.from, a.group, a.surf), (None, "", None, None, None));
        // Enter with no clicks changes nothing.
        let mut d = add_dialog();
        assert!(matches!(add_submit(&mut d, &[("z", "5")], 0), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // The typed forms the parser reads are unchanged.
        let a = point_add_args("AT=1,2,3 Z=5 D=Edge_of_Pavement N=10 GROUP=Edge_Points").unwrap();
        assert_eq!((a.z, a.desc.as_str(), a.from, a.group.as_deref()), (Some(5.0), "Edge of Pavement", Some(10), Some("Edge_Points")));
        assert_eq!(a.at.as_deref(), Some("1,2,3"));
        assert_eq!(opts_text(&a.opts), "Z=5 D=Edge_of_Pavement N=10 GROUP=Edge_Points");
        let a = point_add_args("SURF=Old_Ground").unwrap();
        assert_eq!(a.surf.as_deref(), Some("Old_Ground"));
        for (bad, want) in [
            ("Z=5 SURF=EG", "Z= or SURF=, not both"),
            ("Z=x", "needs a number"),
            ("Z=NaN", "needs a number"),
            ("N=0", "needs a point number"),
            ("N=x", "needs a point number"),
            ("WAT=1", "Unknown option 'WAT'"),
            ("EG", "write Z="),
        ] {
            let e = point_add_args(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    /// A bad value or a name the typed line can't carry reopens the dialog
    /// with the message and the values as given; Cancel changes nothing.
    #[test]
    fn point_add_dialog_bad_and_cancel() {
        for (fields, surface, want) in [
            (vec![("z", "x")], 0, "needs a number"),
            (vec![("z", "NaN")], 0, "needs a number"),
            (vec![("z", "5")], 1, "Elevation or Surface, not both"),
            // A second word in Z or N would go on the typed line as another
            // option; these used to reach a parse `expect()` and panic.
            (vec![("z", "5 N=3")], 0, "one value"),
            (vec![("z", "5 #ab")], 0, "one value"),
            (vec![("z", "5 AT=1,2")], 0, "one value"),
            (vec![("n", "0")], 0, "needs a point number"),
            (vec![("n", "1 2")], 0, "one value"),
            (vec![("n", "5 Z=3")], 0, "one value"),
            (vec![("desc", "Edge_Old")], 0, "can't hold an underscore"),
            (vec![("group", "Edge_Points")], 0, "can't hold an underscore"),
        ] {
            let mut d = add_dialog();
            assert!(matches!(add_submit(&mut d, &fields, surface), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "z" => &d.z,
                    "desc" => &d.desc,
                    "n" => &d.n,
                    _ => &d.group,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!(d.surface, surface, "choice kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not added:"))));
        }
        // A surface really named Old_Ground goes as SURF=Old_Ground and
        // reads back to itself; with Old Ground beside it, Old Ground's
        // token would find Old_Ground, so it is refused.
        let p = crate::project::tests::temp_project("adddialogunderscore");
        p.save_surface(&align_surface("Old_Ground")).unwrap();
        let mut d = PointAddDialog::from_project(&p);
        assert!(matches!(add_submit(&mut d, &[], 1), CommandStep::NeedPoint));
        assert!(d.error.is_none(), "{:?}", d.error);
        assert_eq!(d.surface, 1);
        p.save_surface(&align_surface("Old Ground")).unwrap();
        let mut d = PointAddDialog::from_project(&p);
        let spaced = d.surfaces.iter().position(|s| s == "Old Ground").unwrap() + 1;
        assert!(matches!(add_submit(&mut d, &[], spaced), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read the values"), "{:?}", d.error);
        // Cancel: nothing dispatched.
        let mut d = add_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(matches!(d.on_point([1.0, 2.0, 3.0]), CommandStep::NeedPoint));
    }

    /// The dialog opens with the first surface and GRID chosen, blank
    /// values, the surfaces shown; and it only opens with surfaces.
    #[test]
    fn point_surf_dialog_fill() {
        let d = surf_dialog();
        assert_eq!((d.surfaces.as_slice(), d.surface, d.layout), (&["EG".to_string(), "Ground".to_string()][..], 0, 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: From Surface", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("value", String::new()),
                ("angle", String::new()),
                ("every", String::new()),
                ("desc", String::new()),
                ("newgroup", "Group 1".to_string()),
                ("n", String::new())
            ]
        );
        let choices: Vec<(&str, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.as_str(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("surface", vec!["EG".to_string(), "Ground".to_string()], 0),
                ("layout", SURF_LAYOUT.iter().map(|s| s.to_string()).collect(), 0),
                ("group", vec!["None".to_string(), "A new group (typed below)".to_string()], 0)
            ]
        );
        let info: String = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("on a grid over it"), "{info}");
        // One label for both layouts: a dialog doesn't update while open.
        let label = |d: &PointSurfDialog| {
            d.dialog()
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .find_map(|c| match c {
                    DialogControl::Text { id, label, .. } if id == "value" => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&d), "Grid spacing (m: dx or dx,dy):");
        for layout in 1..SURF_LAYOUT.len() {
            assert_eq!(label(&PointSurfDialog { layout, ..surf_dialog() }), label(&d));
        }

        // No surfaces: no dialog (the command says so); one is enough.
        let p = crate::project::tests::temp_project("surffill");
        assert!(PointSurfDialog::from_project(&p).is_none());
        p.save_surface(&align_surface("Only")).unwrap();
        let d = PointSurfDialog::from_project(&p).unwrap();
        assert_eq!(d.surfaces, ["Only"]);
    }

    /// OK for GRID dispatches the typed form for the values shown; OK for
    /// POLY opens the polyline pick and dispatches once with the handle. The
    /// typed parser reads both back exactly.
    #[test]
    fn point_surf_dialog_ok() {
        // GRID with a spacing, an angle and the names.
        let mut d = surf_dialog();
        let l = surf_dispatch(&mut d, &[("value", "100,50"), ("angle", "30"), ("desc", "Grid Points"), ("group", "Grid Group"), ("n", "10")], 0, 0);
        assert_eq!(l, "RD_POINTSURF EG GRID=100,50 ANGLE=30 D=Grid_Points GROUP=Grid_Group N=10");
        let a = surf_parsed(&l);
        assert_eq!((a.surface.as_str(), a.grid, a.angle), ("EG", Some((100.0, 50.0)), Some(30.0)));
        assert_eq!((a.desc.as_str(), a.group.as_deref(), a.from), ("Grid Points", Some("Grid_Group"), Some(10)));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // POLY with EVERY, on another surface: the line carries the pick's
        // handle; the spacing field is ignored.
        let mut d = surf_dialog();
        let l = surf_pick(&mut d, &[("value", "ignored"), ("every", "10"), ("n", "20")], 1, 0x1A);
        assert_eq!(l, "RD_POINTSURF Ground EVERY=10 N=20 #1A");
        let a = surf_parsed(&l);
        assert_eq!((a.surface.as_str(), a.grid, a.poly, a.every, a.hex.as_deref()), ("Ground", None, None, Some(10.0), Some("1A")));
        assert_eq!(a.from, Some(20));

        // POLY with nothing else: the same line picks with no EVERY.
        let mut d = surf_dialog();
        let l = surf_pick(&mut d, &[], 0, 0x2B);
        assert_eq!(l, "RD_POINTSURF EG #2B");
        let a = surf_parsed(&l);
        assert_eq!((a.surface.as_str(), a.grid, a.poly, a.hex.as_deref()), ("EG", None, None, Some("2B")));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_surf_dialog_bad_and_cancel() {
        for (fields, surface, layout, want) in [
            (vec![], 0, 0, "Grid spacing: needs a number"),
            (vec![("value", "x")], 0, 0, "needs a number"),
            (vec![("value", "0")], 0, 0, "more than 0"),
            (vec![("value", "-5")], 0, 0, "more than 0"),
            (vec![("value", "10 20")], 0, 0, "one value"),
            (vec![("value", "10,20,30")], 0, 0, "give <dx>"),
            (vec![("value", "10"), ("angle", "x")], 0, 0, "needs a number"),
            (vec![("value", "10"), ("angle", "1 2")], 0, 0, "one value"),
            (vec![("every", "x")], 0, 1, "needs a number"),
            (vec![("every", "0")], 0, 1, "distance more than 0"),
            (vec![("every", "1 2")], 0, 1, "one value"),
            (vec![("value", "10"), ("n", "0")], 0, 0, "needs a point number"),
            (vec![("n", "1 2")], 0, 0, "one value"),
            (vec![("desc", "Edge_Old")], 0, 0, "can't hold an underscore"),
            (vec![("group", "Old_Ground")], 0, 0, "can't hold an underscore"),
        ] {
            let mut d = surf_dialog();
            assert!(matches!(surf_submit(&mut d, &fields, surface, layout), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "value" => &d.value,
                    "angle" => &d.angle,
                    "every" => &d.every,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    _ => &d.n,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!((d.surface, d.layout), (surface, layout), "choices kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // Surface names the typed line can't carry: a `=` word reads as an
        // option, a `#` word as a pick; both reopen with the name.
        for name in ["A=1", "Site #2", "Two  Spaces"] {
            let p = crate::project::tests::temp_project("surfbadname");
            p.save_surface(&civil_engine::surface::SurfaceData { name: name.into(), ..align_surface("x") }).unwrap();
            let mut d = PointSurfDialog::from_project(&p).unwrap();
            assert!(matches!(surf_submit(&mut d, &[("value", "50")], 0, 0), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().contains(&format!("can't name '{name}'")), "{name}: {:?}", d.error);
        }
        // A surface with no triangles is refused as the typed form does.
        let p = crate::project::tests::temp_project("surfnotris");
        let empty = civil_engine::surface::SurfaceData { name: "Bare".into(), tin: civil_engine::surface::Tin { vertices: vec![], triangles: vec![] }, ..align_surface("x") };
        p.save_surface(&empty).unwrap();
        let mut d = PointSurfDialog::from_project(&p).unwrap();
        assert!(matches!(surf_submit(&mut d, &[("value", "10")], 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no triangles"), "{:?}", d.error);
        // After a POLY OK, Enter with nothing picked cancels, as the typed
        // form's pick does.
        let mut d = surf_dialog();
        assert!(matches!(surf_submit(&mut d, &[], 0, 1), CommandStep::NeedPoint));
        assert!(d.needs_object_pick());
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.modal_dialog().is_none());
        // Cancel: nothing dispatched.
        let mut d = surf_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A dialog on a project with Main Road (300 m), profile FG, composer
    /// copy Road (lanes and shoulders both sides, so `ETW_R` and `EPS_L`)
    /// and corridors Main Corr and Side Corr on them.
    fn corridor_dialog() -> PointCorridorDialog {
        use civil_engine::corridor::CorridorData;
        use civil_engine::profile::{Pvi, ProfileData, Source};
        let p = crate::project::tests::temp_project("corridordialog");
        p.save_alignment(&align_line("Main Road", 300.0)).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(300.0, 10.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&fg).unwrap();
        crate::project::tests::save_road_copy(&p, "Road", 0.0);
        for name in ["Main Corr", "Side Corr"] {
            let c = CorridorData { name: name.into(), alignment: "Main Road".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
            p.save_corridor(&c).unwrap();
        }
        PointCorridorDialog::from_project(&p).unwrap()
    }

    /// Submit every text field (those not in `fields` blank) and the choice.
    fn corridor_submit(d: &mut PointCorridorDialog, fields: &[(&str, &str)], corridor: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for id in ["codes", "from", "to", "desc", "group", "n"] {
            let t = fields.iter().find(|(i, _)| *i == id).map_or("", |(_, t)| *t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        v.insert("corridor".to_string(), DialogValue::Choice { index: corridor, text: d.corridors[corridor].clone() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn corridor_dispatch(d: &mut PointCorridorDialog, fields: &[(&str, &str)], corridor: usize) -> String {
        match corridor_submit(d, fields, corridor) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// The line as the typed `RD_POINTCORRIDOR` reads it.
    fn corridor_parsed(l: &str) -> PointCorridorArgs {
        point_corridor_args(l.strip_prefix("RD_POINTCORRIDOR ").unwrap()).unwrap()
    }

    /// The typed parser reads the forms the dialog writes; a blank line names
    /// the only corridor, and its refusals are the ones the dialog shows.
    #[test]
    fn point_corridor_args_read_typed_lines() {
        let a = point_corridor_args("Main Corr CODES=ETW_R,EPS_L FROM=0+100 TO=200 D=Edge_of_Pavement GROUP=Edge_Points N=10").unwrap();
        assert_eq!(a, PointCorridorArgs {
            name: "Main Corr".into(),
            codes: Some(vec!["ETW_R".into(), "EPS_L".into()]),
            from: Some(100.0),
            to: Some(200.0),
            desc: "Edge of Pavement".into(),
            group: Some("Edge_Points".into()),
            n: Some(10),
        });
        let a = point_corridor_args("Corr CODES=*").unwrap();
        assert_eq!((a.name.as_str(), a.codes, a.from, a.to, a.n), ("Corr", None, None, None, None));
        let a = point_corridor_args("Main_Corr").unwrap();
        assert_eq!((a.name.as_str(), a.codes, a.desc.as_str()), ("Main_Corr", None, ""));
        let a = point_corridor_args("").unwrap();
        assert_eq!((a.name.as_str(), a.codes, a.from), ("", None, None));
        for (bad, want) in [
            ("Corr CODES=", "give codes, or * for all"),
            ("Corr CODES=,,", "give codes, or * for all"),
            ("Corr FROM=x", "'x' is not a station"),
            ("Corr FROM=200 TO=100", "FROM=200 is past TO=100."),
            ("Corr N=0", "needs a point number"),
            ("Corr K=1", "Unknown option 'K'"),
        ] {
            let e = point_corridor_args(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    /// Every corridor, the first picked, every field blank; only with a
    /// corridor.
    #[test]
    fn point_corridor_dialog_fill() {
        let d = corridor_dialog();
        assert_eq!((d.corridors.as_slice(), d.corridor), (&["Main Corr".to_string(), "Side Corr".to_string()][..], 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("New Points: From Corridor", "Add points"));
        let texts: Vec<(&str, String)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(texts, [("codes", String::new()), ("from", String::new()), ("to", String::new()), ("desc", String::new()), ("newgroup", "Group 1".to_string()), ("n", String::new())]);
        let choice = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "corridor" => Some((options.clone(), *default_index)),
            _ => None,
        });
        assert_eq!(choice, Some((vec!["Main Corr".to_string(), "Side Corr".to_string()], 0)));
        let info: String = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(!info.contains("Project '"), "no recital of the project: {info}");
        assert!(info.contains("one of the codes"), "{info}");
        // No corridors: no dialog (the command says so); one is enough.
        let p = crate::project::tests::temp_project("corridorfill");
        assert!(PointCorridorDialog::from_project(&p).is_none());
        p.save_corridor(&civil_engine::corridor::CorridorData { name: "Only".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None }).unwrap();
        assert_eq!(PointCorridorDialog::from_project(&p).unwrap().corridors, ["Only"]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly.
    #[test]
    fn point_corridor_dialog_ok() {
        let mut d = corridor_dialog();
        let l = corridor_dispatch(&mut d, &[("codes", "ETW_R,EPS_L"), ("from", "0+100"), ("to", "200"), ("desc", "Edge Points"), ("group", "Rim Group"), ("n", "10")], 0);
        assert_eq!(l, "RD_POINTCORRIDOR Main Corr CODES=ETW_R,EPS_L FROM=0+100 TO=200 D=Edge_Points GROUP=Rim_Group N=10");
        let a = corridor_parsed(&l);
        assert_eq!((a.name.as_str(), a.codes, a.from, a.to, a.n), ("Main Corr", Some(vec!["ETW_R".into(), "EPS_L".into()]), Some(100.0), Some(200.0), Some(10)));
        assert_eq!((a.desc.as_str(), a.group.as_deref()), ("Edge Points", Some("Rim_Group")));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Every code (`*`) and another corridor; the other fields left blank.
        let mut d = corridor_dialog();
        let l = corridor_dispatch(&mut d, &[("codes", "*")], 1);
        assert_eq!(l, "RD_POINTCORRIDOR Side Corr CODES=*");
        assert_eq!(corridor_parsed(&l).codes, None);

        // Nothing at all: the whole corridor, every code.
        let mut d = corridor_dialog();
        assert_eq!(corridor_dispatch(&mut d, &[], 0), "RD_POINTCORRIDOR Main Corr");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn point_corridor_dialog_bad_and_cancel() {
        for (fields, corridor, want) in [
            (vec![("codes", "NOPE")], 0, "No code NOPE"),
            (vec![("codes", "ETW_R, EPS_L")], 0, "one value"),
            (vec![("codes", ",")], 0, "give codes, or * for all"),
            (vec![("from", "x")], 0, "'x' is not a station"),
            (vec![("from", "200"), ("to", "100")], 0, "is past"),
            (vec![("from", "255"), ("to", "260")], 0, "No corridor points"),
            (vec![("n", "0")], 0, "needs a point number"),
            (vec![("n", "1 2")], 0, "one value"),
            (vec![("desc", "Edge_Old")], 0, "can't hold an underscore"),
            (vec![("group", "Old_Ground")], 0, "can't hold an underscore"),
        ] {
            let mut d = corridor_dialog();
            assert!(matches!(corridor_submit(&mut d, &fields, corridor), CommandStep::NeedPoint), "{fields:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{fields:?}: {:?}", d.error);
            for (id, t) in &fields {
                let shown = match *id {
                    "codes" => &d.codes,
                    "from" => &d.from,
                    "to" => &d.to,
                    "desc" => &d.desc,
                    "group" => &d.group,
                    _ => &d.n,
                };
                assert_eq!(shown.as_str(), *t, "{id} kept");
            }
            assert_eq!(d.corridor, corridor, "choice kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // Corridor names the typed line can't carry: a `=` word reads as an
        // option, a `#` word as a pick; both reopen with the name.
        for name in ["A=1", "Site #2", "Two  Spaces"] {
            let p = crate::project::tests::temp_project("corridorbadname");
            let mut d = PointCorridorDialog::new(&p, vec![name.into()]);
            assert!(matches!(corridor_submit(&mut d, &[], 0), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().contains(&format!("can't name '{name}'")), "{name}: {:?}", d.error);
        }
        // Cancel: nothing dispatched.
        let mut d = corridor_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A corridor named with a real `_` (RD_CORRIDOR with no NAME keeps the
    /// alignment's name as it is) is reachable from the dialog and the typed
    /// line, and `A_B` and `A B` are two corridors that each pick themselves.
    #[test]
    fn point_corridor_name_resolution() {
        use civil_engine::corridor::CorridorData;
        use civil_engine::profile::{Pvi, ProfileData, Source};
        let p = crate::project::tests::temp_project("corridorunderscore");
        p.save_alignment(&align_line("Main Road", 300.0)).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(300.0, 10.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&fg).unwrap();
        crate::project::tests::save_road_copy(&p, "Road", 0.0);
        let corridor = |name: &str| CorridorData { name: name.into(), alignment: "Main Road".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
        for name in ["Main_Road", "A_B", "A B"] {
            p.save_corridor(&corridor(name)).unwrap();
        }
        // Typed: the exact name first, `_` and all; each of the pair picks
        // itself. `_` reads as a space only when no corridor has that name.
        assert_eq!(named_corridor(&p, "Main_Road").unwrap().name, "Main_Road");
        assert_eq!(named_corridor(&p, "A_B").unwrap().name, "A_B");
        assert_eq!(named_corridor(&p, "A B").unwrap().name, "A B");
        assert_eq!(named_corridor(&p, "MAIN_ROAD").unwrap().name, "Main_Road", "case counts after the exact name");
        let only = crate::project::tests::temp_project("corridorspacedonly");
        only.save_corridor(&corridor("A B")).unwrap();
        assert_eq!(named_corridor(&only, "A_B").unwrap().name, "A B");
        // Dialog: the `_` name is offered, dispatches as itself, and the
        // line read back resolves to it; the pair keeps their names too.
        for name in ["Main_Road", "A_B", "A B"] {
            let mut d = PointCorridorDialog::from_project(&p).unwrap();
            let i = d.corridors.iter().position(|n| n == name).unwrap();
            let l = corridor_dispatch(&mut d, &[], i);
            assert_eq!(l, format!("RD_POINTCORRIDOR {name}"));
            assert_eq!(named_corridor(&p, &corridor_parsed(&l).name).unwrap().name, name);
        }
    }

    /// A typed `SURF=`/`GROUP=` is passed as typed, and the command's
    /// lookup (find_named) picks the literal `_` name first, then reads it
    /// as a space: a surface or group really named `Old_Ground` is found.
    #[test]
    fn typed_surf_and_group_names_prefer_the_literal_underscore() {
        use civil_engine::points::{PointGroup, PointStore};
        use civil_engine::surface::{Definition, SurfaceData};
        let surf = |name: &str| SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Tin,
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Default::default(),
        };
        let both = crate::project::tests::temp_project("typedsurfnames");
        for n in ["Old Ground", "Old_Ground"] {
            both.save_surface(&surf(n)).unwrap();
        }
        let a = point_add_args("SURF=Old_Ground").unwrap();
        assert_eq!(both.surface(a.surf.as_deref().unwrap()).unwrap().name, "Old_Ground");
        let spaced = crate::project::tests::temp_project("typedsurfspaced");
        spaced.save_surface(&surf("Old Ground")).unwrap();
        assert_eq!(spaced.surface(a.surf.as_deref().unwrap()).unwrap().name, "Old Ground");

        let store = |names: &[&str]| PointStore { points: vec![], groups: names.iter().map(|n| PointGroup { name: (*n).into(), ..Default::default() }).collect(), ..Default::default() };
        let a = stakeout_args("Main Road GROUP=Old_Ground").unwrap();
        let group = |s: &PointStore| s.group(a.group.as_deref().unwrap()).unwrap().name.clone();
        assert_eq!(group(&store(&["Old Ground", "Old_Ground"])), "Old_Ground");
        assert_eq!(group(&store(&["Old Ground"])), "Old Ground");
    }

    fn import_store(groups: &[&str]) -> PointStore {
        PointStore { points: vec![], groups: groups.iter().map(|n| PointGroup { name: (*n).into(), ..Default::default() }).collect(), ..Default::default() }
    }

    /// A CSV file in a temp folder, which the test's thread removes when it
    /// ends even after a panic.
    fn csv_file(tag: &str, text: &str) -> String {
        let dir = civil_engine::test_support::TempDir::new(&format!("ocs-import-{tag}"));
        let path = dir.join("points.csv");
        std::fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn import_dialog(store: PointStore, surfaces: Vec<&str>) -> PointImportDialog {
        PointImportDialog {
            store,
            surfaces: surfaces.iter().map(|s| (*s).to_owned()).collect(),
            step: ImportStep::File,
            file: String::new(),
            format: "PNEZD".into(),
            fmt: None,
            text: String::new(),
            headers: Vec::new(),
            rows: Vec::new(),
            points: 0,
            layer: String::new(),
            group: String::new(),
            surface: String::new(),
            note: None,
            error: None,
            closed: false,
        }
    }

    fn import_values(values: &[(&str, DialogValue)]) -> DialogResponse {
        DialogResponse::Submitted(values.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
    }

    fn shown_text(d: &PointImportDialog, id: &str) -> Option<String> {
        d.modal_dialog()?.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
            DialogControl::FilePicker { id: i, default_path, .. } if i == id => Some(default_path.clone()),
            _ => None,
        })
    }

    fn shown_table(d: &PointImportDialog) -> (Vec<String>, Vec<Vec<String>>) {
        d.modal_dialog()
            .unwrap()
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, allow_add, allow_delete, .. } if id == "preview" => {
                    assert!(!allow_add && !allow_delete);
                    Some((headers.clone(), rows.clone()))
                }
                _ => None,
            })
            .expect("the preview table")
    }

    #[test]
    fn point_import_args_read_the_typed_form() {
        let a = point_import_args("points.csv").unwrap();
        assert_eq!((a.format.as_str(), a.group.as_str(), a.layer.as_str(), a.surface.as_str(), a.path.as_str()), ("PNEZD", "", "", "", "points.csv"));
        let a = point_import_args("format=penzd GROUP=Old_Ground LAYER=C-IMPORT SURFACE=EG points/out file.csv").unwrap();
        assert_eq!(
            (a.format.as_str(), a.group.as_str(), a.layer.as_str(), a.surface.as_str(), a.path.as_str()),
            ("penzd", "Old_Ground", "C-IMPORT", "EG", "points/out file.csv")
        );
        assert!(point_import_args("").is_err());
        assert!(point_import_args("FORMAT=PZD x.csv").unwrap_err().to_string().contains("needs N and E"));
        // An unknown option word stays in the path, as before.
        assert_eq!(point_import_args("FOO=bar x.csv").unwrap().path, "FOO=bar x.csv");
    }

    #[test]
    fn import_plan_resolves_groups_and_surfaces() {
        let store = import_store(&["Old Ground", "A_B"]);
        let surfaces = ["EG".to_string(), "Old Ground".to_string()];
        let plan = |args: &str| import_plan(&point_import_args(args).unwrap(), &store, &surfaces);
        // An existing name by find_named's reading, else a new name with
        // `_` as a space.
        let p = plan("GROUP=Old_Ground x.csv").unwrap();
        assert_eq!(p.group.as_deref(), Some("Old Ground"));
        assert_eq!(plan("GROUP=A_B x.csv").unwrap().group.as_deref(), Some("A_B"));
        assert_eq!(plan("GROUP=New_Group x.csv").unwrap().group.as_deref(), Some("New Group"));
        // A surface keeps the group's points; without a group it uses a
        // group of its own name.
        let p = plan("SURFACE=Old_Ground x.csv").unwrap();
        assert_eq!(p.surface, Some(("Old Ground".into(), "Old Ground".into())));
        let p = plan("GROUP=New_Group SURFACE=EG x.csv").unwrap();
        assert_eq!(p.surface, Some(("EG".into(), "New Group".into())));
        assert_eq!(plan("LAYER=C-IMPORT x.csv").unwrap().layer.as_deref(), Some("C-IMPORT"));
        assert!(plan("SURFACE=A=B x.csv").is_err());
        assert_eq!(plan("x.csv").unwrap(), ImportPlan { group: None, layer: None, surface: None });
    }

    /// Step 1 asks for the file and format; the file's first rows show as
    /// the format's columns. A changed FORMAT refreshes the preview (no
    /// dispatch) and the next Import dispatches one complete typed line.
    #[test]
    fn import_dialog_previews_then_dispatches() {
        let file = csv_file("flow", "1,5000,2000,101.25,EP\n2,5010,2003,,TOP BANK\n");
        let mut d = import_dialog(import_store(&["Old Ground"]), vec!["EG"]);
        let def = d.modal_dialog().expect("step 1 open");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::FilePicker { .. })));
        assert_eq!(shown_text(&d, "format").as_deref(), Some("PNEZD"));
        assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).all(|c| c.id() != Some("preview")));

        let submit = |d: &mut PointImportDialog, values: &[(&str, DialogValue)]| d.on_dialog_response(import_values(values));
        assert!(matches!(
            submit(&mut d, &[("file", DialogValue::FilePath(file.clone())), ("format", DialogValue::Text("PNEZD".into()))]),
            CommandStep::NeedPoint
        ));
        let (headers, rows) = shown_table(&d);
        assert_eq!(headers, ["P", "N", "E", "Z", "D"]);
        assert_eq!(rows[1], ["2", "5010", "2003", "", "TOP BANK"]);
        assert_eq!(d.points, 2);

        // A changed FORMAT shows the new split first; nothing dispatches.
        assert!(matches!(submit(&mut d, &[("format", DialogValue::Text("PENZD".into()))]), CommandStep::NeedPoint));
        let (headers, rows) = shown_table(&d);
        assert_eq!(headers, ["P", "E", "N", "Z", "D"]);
        assert_eq!(rows[0], ["1", "5000", "2000", "101.25", "EP"]);
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(
            |c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("Preview updated for FORMAT=PENZD"))
        ));

        // Import now: one line, complete, no pick.
        let step = submit(
            &mut d,
            &[
                ("format", DialogValue::Text("PENZD".into())),
                ("layer", DialogValue::Text("C-IMPORT".into())),
                ("group", DialogValue::Text("Old_Ground".into())),
                ("surface", DialogValue::Text("EG".into())),
            ],
        );
        let CommandStep::Dispatch(line) = step else { panic!("expected a Dispatch, got {step:?}") };
        assert_eq!(line, format!("RD_POINTIMPORT FORMAT=PENZD LAYER=C-IMPORT GROUP=Old_Ground SURFACE=EG {file}"));
        let read = point_import_args(line.strip_prefix("RD_POINTIMPORT ").unwrap()).unwrap();
        assert_eq!((read.path.as_str(), read.layer.as_str()), (file.as_str(), "C-IMPORT"));
        assert_eq!(import_plan(&read, &d.store, &d.surfaces).unwrap().surface, Some(("EG".into(), "Old Ground".into())));
        assert!(d.modal_dialog().is_none(), "the dialog closes after a dispatch");
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A surface and no group: the line carries no GROUP, and the command
    /// joins the points to a group named for the surface.
    #[test]
    fn import_dialog_surface_alone_makes_its_group() {
        let file = csv_file("surf", "1,0,0,1\n2,1,0,1\n3,0,1,1\n");
        let mut d = import_dialog(PointStore::default(), vec![]);
        assert!(matches!(
            d.on_dialog_response(import_values(&[("file", DialogValue::FilePath(file.clone())), ("format", DialogValue::Text("PNEZD".into()))])),
            CommandStep::NeedPoint
        ));
        let step = d.on_dialog_response(import_values(&[("surface", DialogValue::Text("New Surface".into()))]));
        let CommandStep::Dispatch(line) = step else { panic!("expected a Dispatch, got {step:?}") };
        assert_eq!(line, format!("RD_POINTIMPORT FORMAT=PNEZD SURFACE=New_Surface {file}"));
        let read = point_import_args(line.strip_prefix("RD_POINTIMPORT ").unwrap()).unwrap();
        assert_eq!(import_plan(&read, &d.store, &d.surfaces).unwrap().surface, Some(("New Surface".into(), "New Surface".into())));
    }

    /// Bad values reopen the dialog with the message and the values kept.
    #[test]
    fn import_dialog_refusals() {
        let mut d = import_dialog(PointStore::default(), vec![]);
        // No file, a missing file and a bad format all stay on step 1.
        for (values, want) in [
            (vec![("file", DialogValue::FilePath("  ".into()))], "Choose a file to import."),
            (vec![("file", DialogValue::FilePath("/no/such/file.csv".into()))], "Cannot read /no/such/file.csv"),
            (vec![("file", DialogValue::FilePath(csv_file("bad", "1,0,0\n"))), ("format", DialogValue::Text("PZD".into()))], "needs N and E"),
        ] {
            assert!(matches!(d.on_dialog_response(import_values(&values)), CommandStep::NeedPoint));
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| &r.controls).any(
                |c| matches!(c, DialogControl::InfoText { text, .. } if text.contains(want))
            ), "{want}");
            // Still step 1 (no preview table).
            assert!(def.rows.iter().flat_map(|r| &r.controls).all(|c| c.id() != Some("preview")));
        }

        // Step 2 refusals: a layer with a space and a surface name that
        // is not a name.
        let file = csv_file("refuse", "1,0,0,1\n");
        let mut d = import_dialog(PointStore::default(), vec![]);
        assert!(matches!(
            d.on_dialog_response(import_values(&[("file", DialogValue::FilePath(file.clone())), ("format", DialogValue::Text("PNEZD".into()))])),
            CommandStep::NeedPoint
        ));
        for (values, want) in [
            (vec![("layer", DialogValue::Text("Two Words".into()))], "can't carry a layer name with spaces"),
            (vec![("layer", DialogValue::Text(String::new())), ("surface", DialogValue::Text("A=B".into()))], "can't hold = "),
        ] {
            assert!(matches!(d.on_dialog_response(import_values(&values)), CommandStep::NeedPoint));
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| &r.controls).any(
                |c| matches!(c, DialogControl::InfoText { text, .. } if text.contains(want))
            ), "{want}");
        }

        // Two groups that read alike: the line would read the other one.
        let store = import_store(&["Old Ground", "Old_Ground"]);
        let mut d = import_dialog(store, vec![]);
        assert!(matches!(
            d.on_dialog_response(import_values(&[("file", DialogValue::FilePath(csv_file("ambig", "1,0,0\n"))), ("format", DialogValue::Text("PNEZD".into()))])),
            CommandStep::NeedPoint
        ));
        assert!(matches!(d.on_dialog_response(import_values(&[("group", DialogValue::Text("Old Ground".into()))])), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(
            |c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("would read another point group"))
        ));

        // Cancel changes nothing.
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// Bad typed arguments to the point commands: refused with a message,
    /// never a panic.
    #[test]
    fn bad_point_arguments_are_refused() {
        let mut keys = Vec::new();
        for a in ["X=1", "code MARKER=wat", "code SIZE=0", "code SIZE=nan", "code SIZE=inf", "code FULL=\"unclosed", "code BEFORE=missing", "code DEL extra"] {
            assert!(apply_desc_key(&mut keys, a).is_err(), "apply_desc_key({a:?})");
        }
        assert!(apply_desc_key(&mut keys, "TREE").unwrap().is_some());
        assert!(apply_desc_key(&mut keys, "*").unwrap().is_none());
        for a in ["", "x", "1", "1,2", "1:NaN", "1:inf", "a:1,b:2", "1:2:bad", "1:2,2:3,3:4"] {
            assert!(parse_int_legs("KEY", a).is_err(), "parse_int_legs({a:?})");
        }
        assert!(parse_int_legs("KEY", "1:2,2:3").is_ok());
        assert!(point_import_args("").is_err());
        assert!(point_import_args("FORMAT=ZZZ x.csv").is_err());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = apply_desc_key(&mut keys, a);
            let _ = parse_int_legs("KEY", a);
            let _ = point_import_args(a);
        }
    }

    /// A project with [`renumber_store`]'s points (1, 2, 3, 4, 9 and group
    /// Edge with 4 and 9), and the points locked that are named.
    fn locked_project(tag: &str, locked: &[u32]) -> crate::project::Project {
        let p = crate::project::tests::temp_project(tag);
        let mut store = renumber_store();
        store.set_locked(locked, true);
        p.save_points(&store).unwrap();
        p
    }

    fn says_locked(host: &TestHost, number: u32) {
        let n = number.to_string();
        assert!(host.output.iter().any(|l| l.contains("locked") && l.split(|c: char| !c.is_ascii_digit()).any(|w| w == n)), "{:?}", host.output);
    }

    /// Each command that changes points skips a locked one and names it.
    #[test]
    fn changing_commands_skip_locked_points() {
        let p = locked_project("lockedskip", &[2]);
        let mut host = TestHost::new();
        run_point_edit(&mut host, &p, "1-3 D=EP").unwrap();
        let s = p.points().unwrap();
        assert_eq!((s.get(1).unwrap().desc.as_str(), s.get(2).unwrap().desc.as_str(), s.get(3).unwrap().desc.as_str()), ("EP", "", "EP"));
        says_locked(&host, 2);

        let mut host = TestHost::new();
        run_point_move(&mut host, &p, "* DN=10").unwrap();
        let s = p.points().unwrap();
        assert_eq!(s.get(2).unwrap().northing, 2.0, "locked point 2 not moved");
        assert_eq!(s.get(1).unwrap().northing, 11.0);
        says_locked(&host, 2);

        let mut host = TestHost::new();
        run_point_renumber(&mut host, &p, "1-3 ADD=100").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(2).is_some(), "locked point 2 keeps its number");
        assert!(s.get(101).is_some() && s.get(103).is_some());
        says_locked(&host, 2);

        let mut host = TestHost::new();
        run_point_del(&mut host, &p, "2,101,103").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(2).is_some() && s.get(101).is_none() && s.get(103).is_none());
        says_locked(&host, 2);
    }

    /// Run `test` in this binary under a 16 KiB file-size limit, as the
    /// engine's write-failure checks do: a write past it fails with EFBIG,
    /// like a write to a full disk.
    fn run_limited(test: &str, dir: &std::path::Path) -> std::process::Output {
        let exe = std::env::current_exe().expect("the test binary's own path");
        std::process::Command::new("bash")
            .arg("-c")
            .arg("ulimit -f 16; trap '' XFSZ; exec \"$0\" \"$@\"")
            .arg(exe)
            .arg(test)
            .args(["--exact", "--ignored", "--nocapture"])
            .env("CIVIL_WRITE_LIMIT_TEST", "1")
            .env("CIVIL_WRITE_LIMIT_DIR", dir)
            .output()
            .expect("run the limited child")
    }

    fn assert_child_ran(out: &std::process::Output) {
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "the limited child failed:\n{text}");
        assert!(text.contains("1 passed"), "the limited child did not run its check:\n{text}");
    }

    /// The bin holds every earlier delete, and RD_POINTDEL rewrites it
    /// before points.json: a half bin (disk full, a killed process) would
    /// lose the earlier points while a later retry starts from what is
    /// left. The old bin and points.json must both survive the refusal.
    #[test]
    fn a_point_delete_that_cannot_write_its_bin_changes_nothing() {
        let root = civil_engine::test_support::TempDir::new("pointdel-limit");
        let p = crate::project::Project::create(root.path(), "P").unwrap();
        let big = "D".repeat(10 * 1024);
        let pt = |number: u32, desc: String| civil_engine::points::CogoPoint {
            number,
            name: None,
            northing: f64::from(number),
            easting: 0.0,
            elevation: Some(100.0),
            desc,
            layer: None,
        };
        let store = civil_engine::points::PointStore { points: vec![pt(1, String::new()), pt(2, big.clone()), pt(3, big)], ..Default::default() };
        p.save_points(&store).unwrap();
        let bin = p.dir.join("points").join("deleted.json");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, serde_json::to_string_pretty(&[pt(90, String::new())]).unwrap()).unwrap();
        let bin_before = std::fs::read(&bin).unwrap();
        let points_before = std::fs::read(p.dir.join("points.json")).unwrap();

        let out = run_limited("commands::points::tests::limited_point_delete_keeps_the_bin", root.path());
        assert_child_ran(&out);
        assert_eq!(std::fs::read(&bin).unwrap(), bin_before, "the earlier deletes are still in the bin");
        assert_eq!(std::fs::read(p.dir.join("points.json")).unwrap(), points_before, "the points are still in the project");
    }

    #[test]
    #[ignore = "run by a_point_delete_that_cannot_write_its_bin_changes_nothing, with a file-size limit"]
    fn limited_point_delete_keeps_the_bin() {
        if std::env::var_os("CIVIL_WRITE_LIMIT_TEST").is_none() {
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os("CIVIL_WRITE_LIMIT_DIR").expect("the parent's project folder"));
        let p = crate::project::Project::open(&root, "P").unwrap();
        let mut host = TestHost::new();
        let err = run_point_del(&mut host, &p, "2-3").expect_err("the bin past the limit fails");
        assert!(err.contains("Cannot write"), "{err}");
    }

    /// A command given only locked points refuses, with the numbers, and
    /// changes nothing.
    #[test]
    fn commands_refuse_when_every_point_given_is_locked() {
        let p = locked_project("lockedrefuse", &[1, 2]);
        let before = p.points().unwrap().points;
        let mut host = TestHost::new();
        let e = run_point_edit(&mut host, &p, "1-2 D=X").unwrap_err();
        assert!(e.contains("locked") && e.contains("1-2"), "{e}");
        assert_eq!(p.points().unwrap().points, before);
        let mut host = TestHost::new();
        assert!(run_point_del(&mut host, &p, "1-2").unwrap_err().contains("locked"));
        assert_eq!(p.points().unwrap().points, before);
        let mut host = TestHost::new();
        assert!(run_point_move(&mut host, &p, "1-2 DN=1").unwrap_err().contains("locked"));
        assert_eq!(p.points().unwrap().points, before);
        let mut host = TestHost::new();
        assert!(run_point_renumber(&mut host, &p, "1-2 ADD=10").unwrap_err().contains("locked"));
        assert_eq!(p.points().unwrap().points, before);
    }

    /// `RD_POINTLOCK` by range and by group, ON and OFF; a number with no
    /// point is reported but the others are locked; bad lines are refused.
    #[test]
    fn lock_command_by_range_and_group() {
        let p = crate::project::tests::temp_project("lockcommand");
        p.save_points(&renumber_store()).unwrap();
        let mut host = TestHost::new();
        run_point_lock(&mut host, &p, "ON POINTS=1-3").unwrap();
        assert_eq!(p.points().unwrap().locked, [1, 2, 3]);
        assert!(host.output.iter().any(|l| l.contains("locked 3 point")), "{:?}", host.output);
        run_point_lock(&mut host, &p, "ON GROUP=Edge").unwrap();
        assert_eq!(p.points().unwrap().locked, [1, 2, 3, 4, 9], "the group's points too");
        run_point_lock(&mut host, &p, "OFF POINTS=2,99").unwrap();
        assert_eq!(p.points().unwrap().locked, [1, 3, 4, 9]);
        let store = p.points().unwrap();
        for a in ["", "OFF", "ON POINTS=0", "ON GROUP=Nope", "ON POINTS=1 GROUP=Edge", "MAYBE POINTS=1", "ON X=1"] {
            assert!(lock_args(a, &store).is_err(), "{a}");
        }
        // Locking again changes nothing and says so.
        run_point_lock(&mut host, &p, "ON POINTS=1").unwrap();
        assert!(host.output.iter().any(|l| l.contains("1 were already locked")), "{:?}", host.output);
    }

    /// The lock dialog builds the typed line from its fields, and refuses
    /// points and a group together, neither, and a range the line can't carry.
    #[test]
    fn lock_dialog_builds_the_typed_line() {
        let p = crate::project::tests::temp_project("lockdialog");
        p.save_points(&renumber_store()).unwrap();
        let dialog = || PointLockDialog::from_project(&p).unwrap().unwrap();
        let submit = |d: &mut PointLockDialog, action: usize, points: &str, group: usize| {
            let text = if group == 0 { String::new() } else { d.groups[group - 1].clone() };
            let v = std::collections::HashMap::from([
                ("action".to_string(), DialogValue::Choice { index: action, text: LOCK_ACTIONS[action].into() }),
                ("points".to_string(), DialogValue::Text(points.into())),
                ("group".to_string(), DialogValue::Choice { index: group, text }),
            ]);
            d.on_dialog_response(DialogResponse::Submitted(v))
        };
        let mut d = dialog();
        assert_eq!(dispatch_of(submit(&mut d, 0, "1-2", 0)), "RD_POINTLOCK ON POINTS=1-2");
        let mut d = dialog();
        assert_eq!(dispatch_of(submit(&mut d, 1, "", 1)), "RD_POINTLOCK OFF GROUP=Edge");
        for (action, points, group, err) in [
            (0, "1", 1, "not both"),
            (0, "", 0, "Give the point numbers"),
            (0, "1=2", 0, "no = or #"),
            (0, "99", 0, "No points numbered"),
        ] {
            let mut d = dialog();
            assert!(matches!(submit(&mut d, action, points, group), CommandStep::NeedPoint), "{points:?}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
        }
        let info = dialog().modal_dialog().unwrap().rows[0].controls[0].clone();
        assert!(matches!(&info, DialogControl::InfoText { text, .. } if text.contains("No points are locked") && !text.contains("point(s)")), "{info:?}");
    }

    fn new_point(northing: f64) -> civil_engine::points::CogoPoint {
        civil_engine::points::CogoPoint { number: 0, name: None, northing, easting: 0.0, elevation: None, desc: String::new(), layer: None }
    }

    /// `RD_POINTNEXT` shows, sets and refuses bad values; new points start at
    /// the set number, the setting moves past them, and an explicit `N=`
    /// leaves it alone.
    #[test]
    fn next_point_number_starts_created_points() {
        let p = crate::project::tests::temp_project("pointnextcommand");
        p.save_points(&renumber_store()).unwrap();
        let mut host = TestHost::new();
        run_point_next(&mut host, &p, "").unwrap();
        assert!(host.output.iter().any(|l| l.contains("next free number is 10")), "{:?}", host.output);
        run_point_next(&mut host, &p, "20").unwrap();
        assert_eq!(p.points().unwrap().next_number, Some(20));
        add_new_points(&mut host, &p, p.points().unwrap(), vec![new_point(1.0), new_point(2.0)], None, None, "RD_POINTADD").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(20).is_some() && s.get(21).is_some());
        assert_eq!(s.next_number, Some(22), "the setting moves past the points added");
        add_new_points(&mut host, &p, p.points().unwrap(), vec![new_point(3.0)], Some(50), None, "RD_POINTADD").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(50).is_some());
        assert_eq!(s.next_number, Some(22), "an explicit N= leaves the setting alone");
        let mut host = TestHost::new();
        for bad in ["0", "x", "-3", "1 2"] {
            assert!(run_point_next(&mut host, &p, bad).is_err(), "{bad}");
        }
    }

    fn hunt_point(number: u32, northing: f64, easting: f64, elevation: Option<f64>, desc: &str) -> civil_engine::points::CogoPoint {
        civil_engine::points::CogoPoint { number, name: None, northing, easting, elevation, desc: desc.into(), layer: None }
    }

    fn hunt_store(points: Vec<civil_engine::points::CogoPoint>) -> civil_engine::points::PointStore {
        let mut s = civil_engine::points::PointStore { points, ..Default::default() };
        s.ensure_all_points();
        s
    }

    /// Every point command saves to the project and the change reloads.
    #[test]
    fn point_commands_persist_through_save_and_load() {
        let p = crate::project::tests::temp_project("pointshunt-save");
        let store = hunt_store(vec![
            hunt_point(1, 0.0, 0.0, Some(10.0), "A"),
            hunt_point(2, 10.0, 0.0, Some(20.0), "B"),
            hunt_point(3, 20.0, 0.0, None, "C"),
        ]);
        p.save_points(&store).unwrap();
        let mut host = TestHost::new();
        run_point_edit(&mut host, &p, "1 Z=42 D=TOP_BANK").unwrap();
        let a = p.points().unwrap().get(1).cloned().unwrap();
        assert_eq!((a.elevation, a.desc.as_str()), (Some(42.0), "TOP BANK"));
        run_point_move(&mut host, &p, "1 DN=10 DE=-5").unwrap();
        let a = p.points().unwrap().get(1).cloned().unwrap();
        assert!((a.northing - 10.0).abs() < 1e-9 && (a.easting + 5.0).abs() < 1e-9, "{a:?}");
        run_point_renumber(&mut host, &p, "2 ADD=10").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(12).is_some() && s.get(2).is_none());
        run_point_lock(&mut host, &p, "ON POINTS=12").unwrap();
        assert!(p.points().unwrap().is_locked(12));
        run_point_next(&mut host, &p, "100").unwrap();
        assert_eq!(p.points().unwrap().next_number, Some(100));
        run_point_del(&mut host, &p, "3").unwrap();
        assert!(p.points().unwrap().get(3).is_none());
        let bin = std::fs::read_to_string(p.dir.join("points/deleted.json")).unwrap();
        assert!(bin.contains("\"number\": 3"), "{bin}");
    }

    /// A locked point is skipped (and named) by edit, move, delete and
    /// renumber, and stays on disk as it was.
    #[test]
    fn locked_points_are_skipped_by_every_command() {
        let p = crate::project::tests::temp_project("pointshunt-locked");
        p.save_points(&hunt_store(vec![
            hunt_point(1, 0.0, 0.0, Some(10.0), "A"),
            hunt_point(2, 10.0, 0.0, Some(20.0), "B"),
            hunt_point(3, 20.0, 0.0, Some(30.0), "C"),
        ]))
        .unwrap();
        let mut host = TestHost::new();
        run_point_lock(&mut host, &p, "ON POINTS=2").unwrap();
        let locked = p.points().unwrap().get(2).cloned().unwrap();
        run_point_edit(&mut host, &p, "1-2 Z=99").unwrap();
        let s = p.points().unwrap();
        assert_eq!(s.get(1).unwrap().elevation, Some(99.0));
        assert_eq!(s.get(2), Some(&locked));
        assert!(host.output.iter().any(|l| l.contains("Point 2 is locked and was skipped. Unlock it with")), "{:?}", host.output);
        let e = run_point_move(&mut host, &p, "2 DN=5").unwrap_err();
        assert!(e.contains("locked"), "{e}");
        assert_eq!(p.points().unwrap().get(2), Some(&locked));
        let e = run_point_renumber(&mut host, &p, "2 ADD=5").unwrap_err();
        assert!(e.contains("locked"), "{e}");
        run_point_del(&mut host, &p, "1-2").unwrap();
        let s = p.points().unwrap();
        assert!(s.get(1).is_none() && s.get(2) == Some(&locked));
    }

    /// Renumbering onto a number used outside the range is refused, naming
    /// the clash (and a locked one as locked); nothing is saved.
    #[test]
    fn renumber_command_refuses_collisions() {
        let p = crate::project::tests::temp_project("pointshunt-clash");
        p.save_points(&hunt_store(vec![
            hunt_point(1, 0.0, 0.0, None, "A"),
            hunt_point(2, 0.0, 0.0, None, "B"),
            hunt_point(3, 0.0, 0.0, None, "C"),
        ]))
        .unwrap();
        let mut host = TestHost::new();
        let before = p.points().unwrap();
        let e = run_point_renumber(&mut host, &p, "1 ADD=1").unwrap_err();
        assert!(e.contains("1 → 2"), "{e}");
        assert_eq!(p.points().unwrap(), before, "a refusal saves nothing");
        run_point_lock(&mut host, &p, "ON POINTS=2").unwrap();
        let e = run_point_renumber(&mut host, &p, "1 ADD=1").unwrap_err();
        assert!(e.contains("1 → 2") && e.contains("(locked)"), "{e}");
        // Moving a block as a block is fine.
        run_point_renumber(&mut host, &p, "1 ADD=10").unwrap();
        assert_eq!(p.points().unwrap().points.iter().map(|q| q.number).collect::<Vec<_>>(), vec![2, 3, 11]);
    }

    /// CSV out and back through the commands: the same points to 1e-6,
    /// descriptions with commas and quotes included; GROUP= exports a group.
    #[test]
    fn csv_export_then_import_round_trips_through_the_commands() {
        let src = crate::project::tests::temp_project("pointshunt-csv-src");
        let pts = vec![
            hunt_point(1, 1234.567891, -0.000049, Some(101.234567), "TOP BANK, LEFT"),
            hunt_point(2, 5_000_000.123456, 2_000_000.987654, None, "He said \"hi\""),
            hunt_point(3, -0.5, 0.25, Some(-3.5), "CL & <x>"),
        ];
        src.save_points(&hunt_store(pts.clone())).unwrap();
        let file = src.dir.join("points").join("out.csv");
        let mut host = TestHost::new();
        run_point_export(&mut host, &src, &file.display().to_string()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("1234.567891"), "{text}");
        let dst = crate::project::tests::temp_project("pointshunt-csv-dst");
        run_point_import(&mut host, &dst, &file.display().to_string()).unwrap();
        let s = dst.points().unwrap();
        assert_eq!(s.points.len(), pts.len(), "{:?}\n{text}", host.output);
        for (a, b) in pts.iter().zip(&s.points) {
            assert_eq!((a.number, a.desc.as_str()), (b.number, b.desc.as_str()), "{text}");
            assert!((a.northing - b.northing).abs() <= 1e-6 && (a.easting - b.easting).abs() <= 1e-6, "{a:?} -> {b:?}\n{text}");
            match (a.elevation, b.elevation) {
                (Some(x), Some(y)) => assert!((x - y).abs() <= 1e-6, "{x} -> {y}\n{text}"),
                (x, y) => assert_eq!(x.is_some(), y.is_some(), "{x:?} -> {y:?}"),
            }
        }
        let grouped = crate::project::tests::temp_project("pointshunt-csv-group");
        run_point_import(&mut host, &grouped, &format!("GROUP=Topo {}", file.display())).unwrap();
        assert_eq!(grouped.points().unwrap().members("Topo").unwrap(), vec![1, 2, 3]);
        let gfile = grouped.dir.join("group.csv");
        run_point_export(&mut host, &grouped, &format!("GROUP=Topo {}", gfile.display())).unwrap();
        assert_eq!(std::fs::read_to_string(&gfile).unwrap().lines().count(), 3);
    }

    /// Bad CSV rows are printed with their line numbers; nothing NaN is
    /// stored; a file with no points is refused.
    #[test]
    fn bad_csv_rows_are_named_by_the_import() {
        let p = crate::project::tests::temp_project("pointshunt-badcsv");
        let dir = p.dir.join("points");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.csv");
        std::fs::write(&path, "1,1,2,3,EP\n2,x,0,4,BAD\n3,5,6,zz,CL\n4,NaN,7,8,NAN\n").unwrap();
        let mut host = TestHost::new();
        run_point_import(&mut host, &p, &path.display().to_string()).unwrap();
        let out = host.output.join("\n");
        assert!(out.contains("warning: Line 2: no coordinates"), "{out}");
        assert!(out.contains("warning: Line 3: elevation 'zz'"), "{out}");
        assert!(out.contains("warning: Line 4: no coordinates"), "{out}");
        let s = p.points().unwrap();
        assert_eq!(s.points.iter().map(|q| q.number).collect::<Vec<_>>(), vec![1, 3]);
        for q in &s.points {
            assert!(q.northing.is_finite() && q.easting.is_finite() && q.elevation.is_none_or(f64::is_finite), "{q:?}");
        }
        let empty = dir.join("empty.csv");
        std::fs::write(&empty, "# nothing here\n").unwrap();
        let e = run_point_import(&mut host, &p, &empty.display().to_string()).unwrap_err();
        assert!(e.contains("No points found"), "{e}");
    }

    /// One import is one undo step even when SURFACE= makes a surface too.
    /// The surface's drawing used to open a step of its own (RD_SURFCREATE
    /// for a new one, a second RD_POINTIMPORT for an existing one), so one
    /// Undo took back only the surface and left the points drawn.
    #[test]
    fn an_import_that_makes_a_surface_is_one_undo_step() {
        let p = crate::project::tests::temp_project("pointshunt-import-surface");
        let csv = p.dir.join("import.csv");
        std::fs::create_dir_all(csv.parent().unwrap()).unwrap();
        std::fs::write(&csv, "1,10,20,30,EP 12\n2,30,20,31,EP 13\n3,50,10,32,CL\n").unwrap();
        let mut host = TestHost::new();
        run_point_import(&mut host, &p, &format!("GROUP=Ground SURFACE=EG {}", csv.display())).unwrap();
        assert!(p.surface_stored("EG").is_ok(), "the surface was made: {}", host.output.join("\n"));
        assert_eq!(host.undos, ["Import Points"], "the new surface joins the import's one undo step");

        // The same with a surface that already exists: its rebuilding joins
        // the import's step too.
        let more = p.dir.join("more.csv");
        std::fs::write(&more, "4,70,20,33,EP 14\n").unwrap();
        run_point_import(&mut host, &p, &format!("GROUP=Ground SURFACE=EG {}", more.display())).unwrap();
        assert_eq!(host.undos, ["Import Points", "Import Points"], "the existing surface joins the import's one undo step");
    }

    /// RD_DESCKEY's typed line adds a key; an import applies the key's group
    /// (and an explicit LAYER=); DESC=FULL writes its full description.
    #[test]
    fn description_keys_apply_on_import_and_export_full() {
        let p = crate::project::tests::temp_project("pointshunt-keys");
        let mut keys = Vec::new();
        let made = apply_desc_key(&mut keys, "EP* LAYER=C-TOPO GROUP=EP_Group FULL=Edge_$0_at_$1").unwrap();
        assert_eq!(made.as_deref(), Some("added key 'EP*'"));
        assert!(keys[0].matches("EP 12"));
        assert_eq!(keys[0].full.as_deref(), Some("Edge $0 at $1"));
        assert_eq!(keys[0].group.as_deref(), Some("EP Group"));
        p.save_desc_keys(&keys).unwrap();
        let csv = p.dir.join("points").join("ep.csv");
        std::fs::create_dir_all(csv.parent().unwrap()).unwrap();
        std::fs::write(&csv, "1,10,20,30,EP 12\n").unwrap();
        let mut host = TestHost::new();
        run_point_import(&mut host, &p, &format!("LAYER=C-POINTS {}", csv.display())).unwrap();
        let s = p.points().unwrap();
        assert_eq!(s.get(1).unwrap().layer.as_deref(), Some("C-POINTS"));
        assert_eq!(s.members("EP Group").unwrap(), vec![1]);
        let full = p.dir.join("full.csv");
        run_point_export(&mut host, &p, &format!("DESC=FULL {}", full.display())).unwrap();
        let text = std::fs::read_to_string(&full).unwrap();
        assert!(text.contains("Edge EP at 12"), "{text}");
        let dst = crate::project::tests::temp_project("pointshunt-keys-dst");
        run_point_import(&mut host, &dst, &full.display().to_string()).unwrap();
        assert_eq!(dst.points().unwrap().get(1).unwrap().desc, "Edge EP at 12");
    }

    /// RD_STAKEOUT writes the report: stations and offsets, with the points
    /// off the alignment in their own block.
    #[test]
    fn stakeout_writes_the_report() {
        use civil_engine::alignment::data::{ElementData, LineData};
        let p = crate::project::tests::temp_project("pointshunt-stake");
        let line = ElementData::Line(LineData {
            name: None,
            desc: None,
            sta_start: Some(0.0),
            start: civil_engine::Point::new(0.0, 0.0),
            end: civil_engine::Point::new(100.0, 0.0),
            length: None,
            dir: None,
        });
        p.save_alignment(&civil_engine::alignment::AlignmentData { name: Some("Line".into()), coord_geom: vec![line], ..Default::default() }).unwrap();
        p.save_points(&hunt_store(vec![hunt_point(1, 10.0, 5.0, Some(12.0), "EP"), hunt_point(2, 150.0, 0.0, None, "OFF")])).unwrap();
        let mut host = TestHost::new();
        run_stakeout(&mut host, &p, "Line", None, None, None).unwrap();
        let text = std::fs::read_to_string(p.dir.join("reports").join("Line_Stakeout.csv")).unwrap();
        assert!(text.contains("Point,Description,Northing,Easting,Elevation,Station,Offset"), "{text}");
        assert!(text.contains("1,EP,10.000,5.000,12.000,0+010.000,5.000"), "{text}");
        assert!(text.contains("Off the alignment") && text.contains("2,OFF"), "{text}");
        assert!(host.output.iter().any(|l| l.contains("1 point is not beside 'Line'")), "{:?}", host.output);
        run_stakeout(&mut host, &p, "Line", None, Some(vec![1]), None).unwrap();
        assert!(run_stakeout(&mut host, &p, "Nope", None, None, None).is_err());
        assert!(run_stakeout(&mut host, &p, "Line", Some("Missing".into()), None, None).is_err());
    }

    /// The user's real Cad_Test points (a copy of `points.json`, never the
    /// original): they load, export and import back at 1e-6, and locked
    /// points stay put on real data too.
    #[test]
    fn real_cad_test_points_round_trip_through_the_commands() {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let source = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| home.join("CivilProjects/Cad_Test"));
        if !source.join("points.json").is_file() {
            eprintln!("skipping: no Cad_Test points at {}", source.display());
            return;
        }
        let p = crate::project::tests::temp_project("pointshunt-real");
        std::fs::copy(source.join("points.json"), p.dir.join("points.json")).unwrap();
        let store = p.points().unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        assert!(store.points.len() > 1000, "{}", plural(store.points.len(), "point"));
        let mut host = TestHost::new();
        let file = p.dir.join("points").join("real.csv");
        run_point_export(&mut host, &p, &file.display().to_string()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), store.points.len(), "every point was exported");
        // The first 300 rows go back through the import command: the whole
        // file would spend the test drawing 17,000 entities. The engine test
        // round-trips every row.
        let some = p.dir.join("points").join("some.csv");
        let head: String = text.lines().take(300).map(|l| format!("{l}\n")).collect();
        std::fs::write(&some, head).unwrap();
        let dst = crate::project::tests::temp_project("pointshunt-real-dst");
        run_point_import(&mut host, &dst, &some.display().to_string()).unwrap();
        let back = dst.points().unwrap();
        assert_eq!(back.points.len(), 300);
        for a in store.points.iter().take(300) {
            let b = back.get(a.number).unwrap_or_else(|| panic!("point {} did not come back", a.number));
            assert_eq!(a.desc, b.desc, "point {}", a.number);
            assert!((a.northing - b.northing).abs() <= 1e-6 && (a.easting - b.easting).abs() <= 1e-6, "point {}: {a:?} -> {b:?}", a.number);
            match (a.elevation, b.elevation) {
                (Some(x), Some(y)) => assert!((x - y).abs() <= 1e-6, "point {}: {x} -> {y}", a.number),
                (x, y) => assert_eq!(x.is_some(), y.is_some(), "point {}", a.number),
            }
        }
        // A real clash: a point whose next number is used by another.
        if let Some(q) = store.points.iter().find(|q| store.get(q.number + 1).is_some()) {
            let e = run_point_renumber(&mut host, &p, &format!("{} ADD=1", q.number)).unwrap_err();
            assert!(e.contains(&format!("{} → {}", q.number, q.number + 1)), "{e}");
        }
        // Lock everything: no command moves or deletes one. (The real
        // numbers, not 1-1000000: `existing` checks every number given
        // against every point, so a million-number range would crawl.)
        let all = store.points.iter().map(|q| q.number.to_string()).collect::<Vec<_>>().join(",");
        run_point_lock(&mut host, &p, &format!("ON POINTS={all}")).unwrap();
        let locked = p.points().unwrap();
        assert_eq!(locked.locked.len(), store.points.len());
        assert!(run_point_move(&mut host, &p, "* DN=1").is_err());
        assert!(run_point_del(&mut host, &p, &all).is_err());
        assert_eq!(p.points().unwrap(), locked);
    }
}

#[cfg(test)]
mod take_back_tests {
    use super::*;

    /// D4: a click on the last point's mark removes it; Enter adds the rest.
    #[test]
    fn a_click_on_the_last_new_point_takes_it_back() {
        let mut pk = PickNewPoints { opts: "D=TREE".into(), picks: Vec::new() };
        assert_eq!(pk.prompt(), "RD_POINTADD  Pick point 1 location, Enter to finish:");
        pk.on_point([10.0, 20.0, 0.0]);
        pk.on_point([30.0, 40.0, 0.0]);
        assert_eq!(pk.prompt(), "RD_POINTADD  Pick point 3 location (click the last mark again to remove it), Enter to finish:");
        pk.on_point([30.1, 39.9, 0.0]);
        assert_eq!(pk.picks, [[10.0, 20.0, 0.0]], "the second point is taken back");
        assert_eq!(pk.on_cursor_move([500.0, 500.0, 0.0]).len(), 2, "one cross left");
        match pk.on_enter() {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_POINTADD AT=10,20,0 D=TREE"),
            other => panic!("{other:?}"),
        }
    }
}
