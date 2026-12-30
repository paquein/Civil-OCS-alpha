// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan production: `RD_VIEWFRAMES` (Civil 3D's Create View Frames) and
//! `RD_SHEETS` (Create Sheets). The view frame group is recorded in
//! `viewframes.json`, so its frames are cut again and redrawn when its
//! alignment changes, and `RD_SHEETS … REBUILD` remakes its layouts.

use super::*;
use crate::planprod::{self, SheetInfo, SheetSet, ViewFrameGroup, TAG_KIND, VFRM_LAYERS};
use civil_engine::plan_production::{self as pp, Template};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandRequest, LayerConfig, TableOperation};

const VF_KEYS: &str = "PROFILE, SCALE, SHEET, TEMPLATE, OVERLAP, SNAP, START, END, NAME";

fn tag(name: &str) -> Tag {
    Tag::bare(TAG_KIND, name)
}

/// `1:500` or `500`.
fn parse_scale(v: &str) -> Result<f64, String> {
    let t = v.trim();
    let t = t.strip_prefix("1:").unwrap_or(t);
    t.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 1.0 && *x <= 100_000.0).ok_or_else(|| format!("SCALE={v}: write it 1:500 (1 to 100000)"))
}

fn metres(k: &str, v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{k}={v}: needs 0 or more metres"))
}

/// The next free `<alignment> - VF <n>`.
fn default_name(p: &Project, alignment: &str) -> String {
    let taken: Vec<String> = p.view_frame_groups().into_iter().map(|g| g.name.to_lowercase()).collect();
    (1..).map(|n| format!("{alignment} - VF {n}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap()
}

fn find_group(p: &Project, name: &str) -> Result<ViewFrameGroup, String> {
    let groups = p.view_frame_groups();
    let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
    match find_named(&names, name) {
        Some(i) => Ok(groups[i].clone()),
        None if groups.is_empty() => Err(format!("No view frame group '{name}'. {}", Need::ViewFrames.line())),
        None => Err(format!("No view frame group '{name}' (the project has {}).", names.join(", "))),
    }
}

fn alignment_of(p: &Project, g: &ViewFrameGroup) -> Result<Alignment, String> {
    Alignment::new(&p.alignment(&g.alignment)?).map_err(|e| e.to_string())
}

/// Make the plan production layers, the frames' and viewports' not plotted.
fn ensure_layers(host: &mut dyn HostApi) {
    draw::ensure_layers(host);
    for l in [planprod::LAYER_VFRM_FRAME, planprod::LAYER_SHEET_VPORT] {
        host.modify_layer(LayerConfig { name: l.into(), plottable: Some(false), ..Default::default() });
    }
}

/// Draw (or redraw) a group's frames and match lines. Returns the frames.
fn draw_group(host: &mut dyn HostApi, p: &Project, g: &ViewFrameGroup) -> Result<pp::Frames, String> {
    let a = alignment_of(p, g)?;
    let f = g.frames(&a)?;
    let fmt = p.label_set_for(&g.alignment).station_format;
    let ents = planprod::frame_entities(&a, g, &f, fmt);
    draw::erase_tagged(host, &VFRM_LAYERS, &tag(&g.name));
    draw::add_tagged(host, ents, &tag(&g.name));
    Ok(f)
}

/// Redraw the groups drawn here on `alignment` (all when `None`) after it
/// changed, in the caller's undo step. A group whose frames no longer fit
/// keeps what is drawn and is reported.
pub(super) fn redraw_view_frames_into(host: &mut dyn HostApi, p: &Project, alignment: Option<&str>, sum: &mut civil_engine::update::Summary) {
    use civil_engine::update::Kind;
    let groups: Vec<_> = p.view_frame_groups().into_iter().filter(|g| alignment.is_none_or(|a| a.eq_ignore_ascii_case(&g.alignment))).collect();
    if groups.is_empty() {
        return;
    }
    let drawn = draw::drawn_names(host, &VFRM_LAYERS, TAG_KIND);
    for g in groups {
        if !drawn.iter().any(|d| d.eq_ignore_ascii_case(&g.name)) {
            continue;
        }
        match draw_group(host, p, &g) {
            Ok(_) => {
                let note = match &g.sheets {
                    Some(_) if g.sheets_out_of_date(p) => " (sheets out of date: RD_SHEETS makes them again)".to_string(),
                    Some(_) => " (RD_SHEETS makes its sheets again)".into(),
                    None => String::new(),
                };
                sum.updated(Kind::ViewFrames, format!("{}{note}", g.name));
            }
            Err(e) => sum.failed(Kind::ViewFrames, g.name.clone(), e),
        }
    }
}

/// Refuse a layout switch while a command is open in the host (hunt 3:
/// `RD_SHEETS <group>` run by the automation API while a Civil-OCS dialog
/// was still open made the host stop answering, twice).
///
/// Switching layouts makes the host cancel its active command. When that
/// command is a plugin's dialog or prompt, the host asks the plugin to
/// cancel it and waits for the answer, while the plugin is still waiting
/// for the host's answer to the layout switch: neither comes
/// (`docs/host-notes.md`). The plugin cannot close the command itself (the
/// cancel takes the same road), so it asks whether one is open and says
/// what to do. The host tells when asked to run a command line: with one
/// open it refuses `a command is already active` and runs nothing, and
/// `REDRAW`, which it runs otherwise, changes nothing. Any other answer (a
/// host that runs no commands for a plugin, scripts switched off) says
/// nothing about an open command, and the switch goes ahead as before.
fn no_command_open(host: &mut dyn HostApi, doing: &str, again: &str) -> Result<(), String> {
    match host.run_command(CommandRequest::RunQuiet { line: "REDRAW".into() }) {
        Err(e) if e.contains("already active") => Err(format!("A dialog or a prompt is still open, and {doing} switches layouts, which cannot be done under it. Close it (Cancel or Esc), then {again}.")),
        _ => Ok(()),
    }
}

/// Remove a group: its frames, its sheet layouts and their profile views,
/// and its record. One undo group.
fn delete_group(host: &mut dyn HostApi, p: &Project, g: &ViewFrameGroup) -> Result<String, String> {
    if g.sheets.is_some() {
        no_command_open(host, "deleting the group's sheets", "delete the group again")?;
    }
    host.begin_undo_group(&undo_cmd("RD_VIEWFRAMES"));
    let erased = draw::erase_tagged(host, &VFRM_LAYERS, &tag(&g.name));
    let (mut layouts, mut views) = (0, 0);
    if let Some(s) = &g.sheets {
        let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".into() });
        for l in &s.layouts {
            if host.table_operation(TableOperation::LayoutDelete { name: l.clone() }).is_ok() {
                layouts += 1;
            }
        }
        views = remove_profile_views(host, p, &s.profile_views)?;
    }
    let r = p.delete_view_frame_group(&g.name);
    host.end_undo_group();
    r?;
    host.bump_geometry();
    host.set_dirty();
    Ok(format!("Civil-OCS: view frame group '{}' deleted ({erased_entities}, {}, {}).", g.name, plural(layouts, "sheet layout"), plural(views, "profile view"), erased_entities = plural(erased, "entity")))
}

/// Erase and forget the profile views `names`. Returns how many there were.
fn remove_profile_views(host: &mut dyn HostApi, p: &Project, names: &[String]) -> Result<usize, String> {
    if names.is_empty() {
        return Ok(0);
    }
    let mut all = p.profile_views();
    let n = all.len();
    all.retain(|v| !names.iter().any(|d| d.eq_ignore_ascii_case(&v.name)));
    for name in names {
        super::profile::erase_profile_view(host, name);
    }
    if all.len() != n {
        p.save_profile_views(&all)?;
    }
    Ok(n - all.len())
}

/// `RD_VIEWFRAMES <alignment> [PROFILE=] [SCALE=1:500] [SHEET=A1]
/// [TEMPLATE=plan-profile|plan-only] [OVERLAP=<m>] [SNAP=10] [START=]
/// [END=] [NAME=]`, `RD_VIEWFRAMES NAME=<group>` (redraw it as recorded,
/// with any option typed changing it) and `RD_VIEWFRAMES NAME=<group>
/// DELETE`. Bare, a dialog; `RD_VIEWFRAMES DELETE` bare, the delete dialog.
pub fn view_frames(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = ViewFramesDialog::new(&p).ok_or_else(|| Need::Alignment.line())?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (mut opts, hex, rest) = split_args(args);
        let take = |opts: &mut Vec<(String, String)>, k: &str| opts.iter().position(|(o, _)| o == k).map(|i| opts.remove(i).1);
        let name = take(&mut opts, "NAME").map(|n| spaced_name(&n)).transpose()?;
        let groups = p.view_frame_groups();
        let (rest, delete) = split_flag(&rest, "DELETE", p.alignments().iter().filter_map(|d| d.name.as_deref()));
        if delete {
            let n = match (&name, rest.is_empty()) {
                (Some(n), _) => n.clone(),
                (None, false) => rest.clone(),
                (None, true) => {
                    let d = DeleteDialog::new(&p).ok_or("The project has no view frame groups to delete.")?;
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    return Ok(());
                }
            };
            let g = find_group(&p, &n)?;
            let msg = delete_group(host, &p, &g)?;
            host.push_info(&msg);
            return Ok(());
        }
        let record = name.as_ref().and_then(|n| groups.iter().find(|g| g.name.eq_ignore_ascii_case(n)).cloned());
        let alignment = match (hex, rest.is_empty(), &record) {
            (Some(h), _, _) => picked_alignment(host, &h)?,
            (None, false, _) => rest,
            (None, true, Some(r)) => r.alignment.clone(),
            (None, true, None) => return Err("Name the alignment: RD_VIEWFRAMES <alignment> [SCALE=1:500] [SHEET=A1] … (or bare for the dialog).".into()),
        };
        let data = p.alignment(&alignment)?;
        let alignment = data.name.clone().unwrap_or(alignment);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let record = record.filter(|r| r.alignment.eq_ignore_ascii_case(&alignment));
        let mut g = record.clone().unwrap_or_else(|| ViewFrameGroup {
            name: name.clone().unwrap_or_else(|| default_name(&p, &alignment)),
            alignment: alignment.clone(),
            profile: None,
            scale: 500.0,
            sheet: [841.0, 594.0],
            template: Template::PlanProfile,
            overlap: f64::NAN,
            snap: 10.0,
            start: None,
            end: None,
            sheets: None,
        });
        if let Some(n) = &name {
            if record.is_none() && groups.iter().any(|o| o.name.eq_ignore_ascii_case(n)) {
                return Err(format!("View frame group '{n}' is on another alignment; choose another NAME=."));
            }
        }
        let mut overlap_set = record.is_some();
        for (k, v) in &opts {
            match k.as_str() {
                "PROFILE" => {
                    g.profile = if v == "*" {
                        None
                    } else {
                        let profiles = p.profiles(&alignment);
                        let names: Vec<&str> = profiles.iter().map(|q| q.name.as_str()).collect();
                        let i = find_named(&names, v).ok_or_else(|| format!("PROFILE={v}: '{alignment}' has no such profile ({})", if names.is_empty() { "it has none".into() } else { names.join(", ") }))?;
                        Some(profiles[i].name.clone())
                    }
                }
                "SCALE" => g.scale = parse_scale(v)?,
                "SHEET" => g.sheet = pp::sheet_size(v)?,
                "TEMPLATE" => g.template = Template::parse(v)?,
                "OVERLAP" => {
                    g.overlap = metres(k, v)?;
                    overlap_set = true;
                }
                "SNAP" => g.snap = metres(k, v)?,
                "START" => g.start = if v == "-" { None } else { Some(parse_station(v)?) },
                "END" => g.end = if v == "-" { None } else { Some(parse_station(v)?) },
                _ => return Err(format!("Unknown option '{k}' ({VF_KEYS})")),
            }
        }
        if !overlap_set {
            // 10 mm on paper.
            g.overlap = 10.0 * g.scale / 1000.0;
        }
        // Refuse before anything is drawn.
        let f = g.frames(&a)?;
        host.begin_undo_group(&undo_cmd("RD_VIEWFRAMES"));
        ensure_layers(host);
        let drawn = draw_group(host, &p, &g);
        let saved = drawn.as_ref().map_err(|e| e.clone()).and_then(|_| p.save_view_frame_group(&g));
        host.end_undo_group();
        drawn?;
        host.bump_geometry();
        host.set_dirty();
        let l = g.layout()?;
        let (w, h) = pp::frame_size(&l.plan, g.scale);
        let mut msg = format!(
            "Civil-OCS: view frame group '{}' on '{alignment}': {} of {:.1} x {:.1} m ({} on {} {}), {}.",
            g.name,
            plural(f.frames.len(), "frame"),
            w,
            h,
            g.scale_text(),
            pp::sheet_name(g.sheet),
            g.template.as_str(),
            plural(f.match_lines.len(), "match line")
        );
        if let Err(e) = saved {
            msg.push_str(&format!(" It is not recorded, so it will not follow the alignment: {e}."));
        }
        if let Some(s) = &g.sheets {
            msg.push_str(&format!(" Its {} sheets show the frames as they were: RD_SHEETS makes them again.", s.layouts.len()));
        }
        host.push_info(&say_the_buttons(&msg));
        // A group that has its sheets is told how to rebuild them, above.
        if g.sheets.is_none() {
            next_in_job(host, "RD_VIEWFRAMES");
        }
        Ok(())
    });
}

/// The layout name of sheet `n` (1-based).
fn layout_name(prefix: &str, n: usize) -> String {
    format!("{prefix}{n}")
}

/// A layout name OCS takes.
fn check_layout_name(n: &str) -> Result<(), String> {
    if n.trim().is_empty() || n.trim() != n || n.eq_ignore_ascii_case("Model") || n.len() > 255 || n.chars().any(|c| "<>/\\\":;?*|,=`".contains(c)) {
        return Err(format!("'{n}' can't be a layout name (no < > / \\ \" : ; ? * | , = `, not Model): change PREFIX="));
    }
    Ok(())
}

/// The default prefix: `<alignment> Sheet `, or `<group> Sheet ` when
/// another group's sheets use that one.
fn default_prefix(p: &Project, g: &ViewFrameGroup) -> String {
    let mine = format!("{} Sheet ", g.alignment);
    let taken = p.view_frame_groups().iter().any(|o| !o.name.eq_ignore_ascii_case(&g.name) && o.sheets.as_ref().is_some_and(|s| s.prefix.eq_ignore_ascii_case(&mine)));
    if taken {
        format!("{} Sheet ", g.name)
    } else {
        mine
    }
}

/// One profile view per sheet, `<layout> - PV`, over its frame's piece,
/// stacked down from `at` to the right of the alignment (or where the
/// group's views stood before), each keeping the style of the old view of
/// its name.
fn sheet_profile_views(p: &Project, a: &Alignment, g: &ViewFrameGroup, f: &pp::Frames, layouts: &[String]) -> Vec<crate::pview::ProfileView> {
    let old = p.profile_views();
    let names: Vec<String> = layouts.iter().map(|l| format!("{l} - PV")).collect();
    let at = old.iter().find(|v| v.name.eq_ignore_ascii_case(&names[0])).map(|v| v.origin).unwrap_or_else(|| {
        let (lo, hi) = draw::plan_box(a);
        let span = (hi.e - lo.e).max(hi.n - lo.n);
        [hi.e + (0.2 * span).max(200.0), hi.n]
    });
    let set = p.label_set_for(&g.alignment);
    let profiles = p.profiles(&g.alignment);
    let mut views: Vec<_> = f
        .frames
        .iter()
        .zip(&names)
        .map(|(fr, n)| {
            let mut v = crate::pview::ProfileView::new(n, &g.alignment, at);
            v.from = Some(a.internal_to_station(fr.start));
            v.to = Some(a.internal_to_station(fr.end));
            v.profiles = g.profile.clone().map(|n| vec![n]);
            super::profile::carry_style(&mut v, &old);
            if let Some(o) = old.iter().find(|o| o.name.eq_ignore_ascii_case(n)) {
                (v.vexag, v.hgrid, v.vgrid, v.bands, v.band, v.hatch) = (o.vexag, o.hgrid, o.vgrid, o.bands.clone(), o.band.clone(), o.hatch);
            }
            v
        })
        .collect();
    crate::pview::stack_views(&mut views, super::profile::VIEW_STACK_GAP, |v| {
        crate::pview::y_extent(&super::profile::profile_view_drawing(p, v, a, &profiles, &set, &[]).flatten()).unwrap_or((0.0, 0.0))
    });
    views
}

/// Where a profile viewport looks: the middle of the view's station range
/// and of its drawing's height; and whether that height overflows `model_h`.
fn profile_target(p: &Project, a: &Alignment, v: &crate::pview::ProfileView, model_h: f64) -> (planprod::ProfileTarget, bool) {
    let set = p.label_set_for(&v.alignment);
    let profiles = p.profiles(&v.alignment);
    let fr = crate::pview::Frame::new(a, &profiles, v);
    let (lo, hi) = crate::pview::y_extent(&super::profile::profile_view_drawing(p, v, a, &profiles, &set, &[]).flatten()).unwrap_or((v.origin[1], v.origin[1]));
    (planprod::ProfileTarget { center: [v.origin[0] + (fr.sta1 - fr.sta0) / 2.0, (lo + hi) / 2.0] }, hi - lo > model_h + 1e-6)
}

/// `RD_SHEETS <group> [TEMPLATE=plan-profile|plan-only] [PREFIX=<text>]
/// [REBUILD]`: one paper-space layout per frame of the group, named
/// `<prefix><n>`, with a title block, the plan viewport on the frame
/// (turned to it) and, for plan & profile, a profile viewport on a profile
/// view of the frame's stations (`<layout> - PV`, made in model space
/// beside the alignment). REBUILD replaces the sheets made before. A
/// TEMPLATE other than the group's re-cuts the frames for it. Bare, a dialog.
pub fn sheets(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let groups = p.view_frame_groups();
        if args.trim().is_empty() {
            let d = SheetsDialog::new(&groups).map(|d| d.with_stale(&p)).ok_or_else(|| Need::ViewFrames.line())?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, _, rest) = split_args(args);
        let (rest, rebuild) = split_flag(&rest, "REBUILD", groups.iter().map(|g| g.name.as_str()));
        if rest.is_empty() {
            return Err("Name the view frame group: RD_SHEETS <group> [TEMPLATE=] [PREFIX=] [REBUILD].".into());
        }
        let mut g = find_group(&p, &rest)?;
        let mut prefix = None;
        for (k, v) in &opts {
            match k.as_str() {
                "TEMPLATE" => g.template = Template::parse(v)?,
                "PREFIX" => prefix = Some(v.replace('_', " ")),
                _ => return Err(format!("Unknown option '{k}' (TEMPLATE, PREFIX)")),
            }
        }
        if let (Some(s), false) = (&g.sheets, rebuild) {
            let stale = if g.sheets_out_of_date(&p) { ", out of date (its alignment changed since)" } else { "" };
            return Err(format!("View frame group '{}' already has {} sheets{stale}: RD_SHEETS {} REBUILD replaces them.", g.name, s.layouts.len(), g.name));
        }
        let was_stale = g.sheets_out_of_date(&p);
        let prefix = prefix.or_else(|| g.sheets.as_ref().map(|s| s.prefix.clone())).unwrap_or_else(|| default_prefix(&p, &g));
        let a = alignment_of(&p, &g)?;
        let f = g.frames(&a)?;
        let l = g.layout()?;
        let layouts: Vec<String> = (1..=f.frames.len()).map(|n| layout_name(&prefix, n)).collect();
        for n in &layouts {
            check_layout_name(n)?;
        }
        for o in &groups {
            if o.name.eq_ignore_ascii_case(&g.name) {
                continue;
            }
            if let Some(n) = o.sheets.iter().flat_map(|s| &s.layouts).find(|n| layouts.iter().any(|m| m.eq_ignore_ascii_case(n))) {
                return Err(format!("Layout '{n}' belongs to view frame group '{}': choose another PREFIX=.", o.name));
            }
        }
        let views = match g.template {
            Template::PlanProfile => sheet_profile_views(&p, &a, &g, &f, &layouts),
            Template::PlanOnly => Vec::new(),
        };
        let old = g.sheets.clone();
        no_command_open(host, "making sheets", "make the sheets again")?;
        host.begin_undo_group(&undo_cmd("RD_SHEETS"));
        let result = make_sheets(host, &p, &a, &mut g, &f, &l, prefix, layouts, views, old);
        host.end_undo_group();
        let (msg, warnings) = result?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&msg);
        if was_stale {
            host.push_output("  They replace sheets that were out of date (the alignment had changed since).");
        }
        for w in warnings {
            host.push_output(&format!("  {w}"));
        }
        next_in_job(host, "RD_SHEETS");
        Ok(())
    });
}

/// The body of `RD_SHEETS` once everything is checked (see [`sheets`]).
#[allow(clippy::too_many_arguments)]
fn make_sheets(
    host: &mut dyn HostApi,
    p: &Project,
    a: &Alignment,
    g: &mut ViewFrameGroup,
    f: &pp::Frames,
    l: &pp::SheetLayout,
    prefix: String,
    layouts: Vec<String>,
    views: Vec<crate::pview::ProfileView>,
    old: Option<SheetSet>,
) -> Result<(String, Vec<String>), String> {
    let mut warnings = Vec::new();
    // What the sheets are made from, so a later change marks them out of date.
    let hash = p.alignment(&g.alignment).ok().map(|d| pp::alignment_hash(&d));
    // Model space first: the profile views and frames are drawn there.
    host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".into() }).map_err(|e| format!("could not switch to Model: {e}"))?;
    ensure_layers(host);
    draw_group(host, p, g)?;
    if let Some(o) = &old {
        for n in &o.layouts {
            let _ = host.table_operation(TableOperation::LayoutDelete { name: n.clone() });
        }
        let gone: Vec<String> = o.profile_views.iter().filter(|n| !views.iter().any(|v| v.name.eq_ignore_ascii_case(n))).cloned().collect();
        remove_profile_views(host, p, &gone)?;
    }
    if !views.is_empty() {
        let mut all = p.profile_views();
        all.retain(|o| !views.iter().any(|v| v.name.eq_ignore_ascii_case(&o.name)));
        all.extend(views.iter().cloned());
        p.save_profile_views(&all)?;
        for v in &views {
            super::profile::draw_profile_view(host, p, v)?;
        }
    }
    let project_name = p.name.clone();
    let date = civil_engine::history::today();
    let fmt = p.label_set_for(&g.alignment).station_format;
    let n = f.frames.len();
    let mut clipped = 0;
    let mut made = Vec::new();
    for (i, (fr, name)) in f.frames.iter().zip(&layouts).enumerate() {
        let profile = match (l.profile.as_ref(), views.get(i)) {
            (Some(r), Some(v)) => {
                let (t, over) = profile_target(p, a, v, r.h() * g.scale / 1000.0);
                clipped += usize::from(over);
                Some(t)
            }
            _ => None,
        };
        let sta = |s: f64| fmt.format(a.internal_to_station(s));
        let info = SheetInfo {
            project: &project_name,
            title: format!("{} {} to {}", g.alignment, sta(fr.start), sta(fr.end)),
            number: i + 1,
            count: n,
            scale: match g.template {
                Template::PlanProfile => {
                    let vexag = views.get(i).map_or(10.0, |v| v.vexag);
                    format!("H {}  V 1:{}", g.scale_text(), planprod::num(g.scale / vexag))
                }
                Template::PlanOnly => g.scale_text(),
            },
            date: &date,
            back: (i > 0).then(|| planprod::match_text(fmt, a.internal_to_station(fr.start), i)),
            ahead: (i + 1 < n).then(|| planprod::match_text(fmt, a.internal_to_station(fr.end), i + 2)),
        };
        let ents = planprod::sheet_entities(l, fr, g.scale, profile, &info);
        let step = (|| {
            host.table_operation(TableOperation::LayoutCreate { name: name.clone() })?;
            host.table_operation(TableOperation::LayoutSetPage { name: name.clone(), paper_size: Some(l.paper), rotation: Some(0), scale: Some([1.0, 1.0]) })?;
            host.table_operation(TableOperation::LayoutSetCurrent { name: name.clone() })?;
            Ok::<_, String>(())
        })();
        if let Err(e) = step {
            let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".into() });
            g.sheets = Some(SheetSet { prefix: prefix.clone(), layouts: made, profile_views: views.iter().map(|v| v.name.clone()).collect(), alignment_hash: hash });
            let _ = p.save_view_frame_group(g);
            return Err(format!("layout '{name}' could not be made ({e}); {} sheets were made before it. Rename or delete that layout, then RD_SHEETS {} REBUILD.", i, g.name));
        }
        draw::add_tagged(host, ents, &Tag::bare(planprod::SHEET_TAG_KIND, name));
        made.push(name.clone());
    }
    host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".into() }).map_err(|e| format!("could not switch back to Model: {e}"))?;
    g.sheets = Some(SheetSet { prefix, layouts: made, profile_views: views.iter().map(|v| v.name.clone()).collect(), alignment_hash: hash });
    if let Err(e) = p.save_view_frame_group(g) {
        warnings.push(format!("The sheets are not recorded, so REBUILD and DELETE won't find them: {e}."));
    }
    if clipped > 0 {
        warnings.push(format!("{} {}: set the views' DATUM=/HEIGHT= (RD_PROFILEVIEW NAME=…) or a smaller VEXAG, then REBUILD.", plural(clipped, "profile view"), one_or(clipped, "is taller than its viewport and shows cut off", "are taller than their viewports and show cut off")));
    }
    let s = g.sheets.as_ref().unwrap();
    // 'A'..'B' for a run, 'A' alone for one.
    let span = |first: &str, last: &str| if first == last { format!("'{first}'") } else { format!("'{first}'..'{last}'") };
    let msg = format!(
        "Civil-OCS: {} {} sheet{} for view frame group '{}': layout{} {} ({} mm, {}){}.",
        n,
        g.template.as_str(),
        if n == 1 { "" } else { "s" },
        g.name,
        if s.layouts.len() == 1 { "" } else { "s" },
        span(s.layouts.first().map_or("", |x| x.as_str()), s.layouts.last().map_or("", |x| x.as_str())),
        pp::sheet_name(l.paper),
        g.scale_text(),
        if views.is_empty() {
            String::new()
        } else {
            format!(", profile view{} {} beside the alignment", if views.len() == 1 { "" } else { "s" }, span(&views[0].name, &views[views.len() - 1].name))
        }
    );
    Ok((msg, warnings))
}

// --- Dialogs ---

fn text_value(values: &std::collections::HashMap<String, DialogValue>, id: &str) -> String {
    match values.get(id) {
        Some(DialogValue::Text(t)) => t.trim().to_string(),
        Some(DialogValue::Number(n)) => planprod::num(*n),
        _ => String::new(),
    }
}

fn choice_value(values: &std::collections::HashMap<String, DialogValue>, id: &str) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index),
        _ => None,
    }
}

const TEMPLATES: [Template; 2] = [Template::PlanProfile, Template::PlanOnly];
const TEMPLATE_LABELS: [&str; 2] = ["Plan & profile", "Plan only"];

/// The bare `RD_VIEWFRAMES` dialog: alignment, profile, template, sheet,
/// scale, overlap, snap, station range and name. OK dispatches the typed
/// line (no pick after it); a value it can't read keeps it open.
struct ViewFramesDialog {
    alignments: Vec<String>,
    /// Per alignment, the group name the command gives a blank one
    /// (`<alignment> - VF n`): what the name field opens with.
    names: Vec<String>,
    /// Per alignment, its profiles' names: the **Profile shown** list
    /// (hunt, pattern 5: it was a name typed from memory).
    profiles: Vec<Vec<String>>,
    values: std::collections::HashMap<String, DialogValue>,
    error: Option<String>,
    closed: bool,
}

/// The first row of **Profile shown**: no `PROFILE=` on the line.
const EVERY_PROFILE: &str = "Every profile";

impl ViewFramesDialog {
    fn new(p: &Project) -> Option<Self> {
        let alignments: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let names = alignments.iter().map(|a| default_name(p, a)).collect();
        let profiles = alignments.iter().map(|a| p.profiles(a).into_iter().map(|q| q.name).collect()).collect();
        (!alignments.is_empty()).then(|| Self { alignments, names, profiles, values: Default::default(), error: None, closed: false })
    }

    /// The chosen alignment's row.
    fn alignment(&self) -> usize {
        choice_value(&self.values, "alignment").unwrap_or(0).min(self.alignments.len().saturating_sub(1))
    }

    /// The profile chosen in **Profile shown** (blank: every profile), or
    /// why it can't be used. A typed name (a dialog answered as before the
    /// list) is taken as it is.
    fn profile(&self) -> Result<String, String> {
        let of = self.profiles.get(self.alignment()).cloned().unwrap_or_default();
        match self.values.get("profile") {
            Some(DialogValue::Choice { index: 0, .. }) | None => Ok(String::new()),
            Some(DialogValue::Choice { index, text }) => match of.iter().find(|n| *n == text).or_else(|| of.get(index - 1).filter(|_| text.is_empty())) {
                Some(name) => Ok(name.clone()),
                None => Err(format!("'{text}' is not a profile of '{}'; choose one of its profiles", self.alignments[self.alignment()])),
            },
            Some(_) => Ok(text_value(&self.values, "profile")),
        }
    }

    fn text(&self, id: &str, default: &str) -> String {
        match self.values.get(id) {
            Some(_) => text_value(&self.values, id),
            None => default.into(),
        }
    }

    /// The group name as the field shows it: the suggestion for the chosen
    /// alignment (user, 2026-11-25: a real name, never blank), or what was
    /// typed. A suggestion left as it was follows the alignment chosen.
    fn name(&self) -> String {
        let suggested = self.names.get(choice_value(&self.values, "alignment").unwrap_or(0)).cloned().unwrap_or_default();
        match self.values.get("name") {
            Some(_) => {
                let typed = text_value(&self.values, "name");
                if self.names.contains(&typed) { suggested } else { typed }
            }
            None => suggested,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create View Frames").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let t = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: self.text(id, default) };
        d.with_control(DialogControl::InfoText {
            text: "Frames the size of the sheet's plan viewport at the scale, turned along the alignment, with match lines between them; Create Sheets then makes a layout per frame.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.alignments.clone(), default_index: choice_value(&self.values, "alignment").unwrap_or(0) })
        .with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name() })
        .with_control(DialogControl::Choice { id: "template".into(), label: "Sheet type".into(), options: TEMPLATE_LABELS.iter().map(|s| s.to_string()).collect(), default_index: choice_value(&self.values, "template").unwrap_or(0) })
        .with_control(t("sheet", "Sheet size (A0-A4, ANSI-B..E or WxH mm)", "A1"))
        .with_control(t("scale", "Scale", "1:500"))
        // The settings most runs leave alone (AGREED section 7).
        .with_control(super::dialog_rules::options_group_shown(
            vec![
                {
                    let of = self.profiles.get(self.alignment()).cloned().unwrap_or_default();
                    let chosen = self.profile().ok().and_then(|n| of.iter().position(|o| *o == n)).map_or(0, |i| i + 1);
                    DialogControl::Choice { id: "profile".into(), label: "Profile shown".into(), options: std::iter::once(EVERY_PROFILE.to_string()).chain(of).collect(), default_index: chosen }
                },
                t("overlap", "Overlap (m)", ""),
                t("snap", "Match lines on (m)", "10"),
                t("start", "Start station", ""),
                t("end", "End station", ""),
                DialogControl::InfoText { text: "Blank: 10 mm of overlap on paper, the alignment's ends. Match lines fall on multiples of that many metres (0: anywhere).".into(), align_h: None },
            ],
            self.error.is_some() || self.profile().map_or(true, |n| !n.is_empty()) || ["overlap", "start", "end"].iter().any(|id| !self.text(id, "").trim().is_empty()) || self.text("snap", "10").trim() != "10",
        ))
        .submit_label("Create")
    }

    /// The typed line for the submitted values, checked as far as the
    /// dialog can.
    fn line(&self) -> Result<String, String> {
        let v = &self.values;
        let alignment = self.alignments.get(choice_value(v, "alignment").unwrap_or(0)).ok_or("no alignment")?;
        let template = TEMPLATES[choice_value(v, "template").unwrap_or(0).min(1)];
        let mut out = vec!["RD_VIEWFRAMES".to_string(), format!("TEMPLATE={}", template.as_str())];
        let sheet = text_value(v, "sheet");
        if !sheet.is_empty() {
            pp::sheet_size(&sheet)?;
            out.push(format!("SHEET={}", sheet.replace(' ', "")));
        }
        let scale = text_value(v, "scale");
        if !scale.is_empty() {
            out.push(format!("SCALE=1:{}", planprod::num(parse_scale(&scale)?)));
        }
        for (id, key) in [("profile", "PROFILE"), ("overlap", "OVERLAP"), ("snap", "SNAP"), ("start", "START"), ("end", "END"), ("name", "NAME")] {
            // The name left as suggested is the chosen alignment's.
            let x = match id {
                "name" => self.name(),
                "profile" => self.profile()?,
                _ => text_value(v, id),
            };
            if x.is_empty() {
                continue;
            }
            match key {
                "OVERLAP" | "SNAP" => {
                    metres(key, &x)?;
                }
                "START" | "END" => {
                    parse_station(&x)?;
                }
                _ => {}
            }
            out.push(format!("{key}={}", x.split_whitespace().collect::<Vec<_>>().join("_")));
        }
        out.push(alignment.clone());
        Ok(out.join(" "))
    }
}

impl InteractiveCommand for ViewFramesDialog {
    /// Hunt (pattern 1): the suggested name and the **Profile shown** list
    /// follow the alignment chosen in the open dialog. The name field kept
    /// showing the first alignment's suggestion (the line was right, the
    /// field was not). What was typed is kept.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        self.values = super::dialog_rules::event_values(&event);
        // The profile chosen was the other alignment's: it stays chosen
        // when this one has a profile of that name (review B), else the
        // list goes back to every profile.
        let of = self.profiles.get(self.alignment()).cloned().unwrap_or_default();
        let kept = self.profile().ok().and_then(|n| of.iter().position(|o| *o == n).map(|i| DialogValue::Choice { index: i + 1, text: n }));
        self.values.insert("profile".into(), kept.unwrap_or(DialogValue::Choice { index: 0, text: EVERY_PROFILE.into() }));
        // The name the field must show, kept as typed from here on.
        let name = self.name();
        self.values.insert("name".into(), DialogValue::Text(name));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        "RD_VIEWFRAMES  Create view frames:".into()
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
        self.values = values;
        match self.line() {
            Ok(l) => {
                self.closed = true;
                CommandStep::Dispatch(l)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The `RD_VIEWFRAMES DELETE` dialog, the confirm: the group and what goes
/// with it. Delete dispatches the typed line.
struct DeleteDialog {
    groups: Vec<ViewFrameGroup>,
    closed: bool,
}

impl DeleteDialog {
    fn new(p: &Project) -> Option<Self> {
        let groups = p.view_frame_groups();
        (!groups.is_empty()).then(|| Self { groups, closed: false })
    }

    fn dialog(&self) -> DialogDef {
        let labels = self
            .groups
            .iter()
            .map(|g| match &g.sheets {
                Some(s) => format!("{} ({}; {}{} {} too)", g.name, g.alignment, plural(s.layouts.len(), "sheet layout"), if s.profile_views.is_empty() { String::new() } else { format!(" and {}", plural(s.profile_views.len(), "profile view")) }, one_or(s.layouts.len() + s.profile_views.len(), "goes", "go")),
                None => format!("{} ({}; no sheets)", g.name, g.alignment),
            })
            .collect();
        DialogDef::new("Delete View Frames")
            .width(520.0)
            .with_control(DialogControl::InfoText {
                text: "Deletes the group's frames and match lines and its record, and the sheet layouts RD_SHEETS made from it with everything on them, and their profile views. One undo step.".into(),
                align_h: None,
            })
            .with_control(DialogControl::Choice { id: "group".into(), label: "View frame group:".into(), options: labels, default_index: 0 })
            .submit_label("Delete")
    }
}

impl InteractiveCommand for DeleteDialog {
    fn prompt(&self) -> String {
        "RD_VIEWFRAMES  Delete a view frame group:".into()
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
        self.closed = true;
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Done;
        };
        let i = choice_value(&values, "group").unwrap_or(0).min(self.groups.len() - 1);
        CommandStep::Dispatch(format!("RD_VIEWFRAMES NAME={} DELETE", self.groups[i].name.replace(' ', "_")))
    }
}

/// The bare `RD_SHEETS` dialog: group, sheet type and layout prefix. A
/// group with sheets says they will be replaced and dispatches REBUILD.
struct SheetsDialog {
    groups: Vec<ViewFrameGroup>,
    /// Per group: its sheets are out of date.
    stale: Vec<bool>,
    values: std::collections::HashMap<String, DialogValue>,
    error: Option<String>,
    closed: bool,
}

impl SheetsDialog {
    fn new(groups: &[ViewFrameGroup]) -> Option<Self> {
        (!groups.is_empty()).then(|| Self { groups: groups.to_vec(), stale: vec![false; groups.len()], values: Default::default(), error: None, closed: false })
    }

    /// Mark the groups whose sheets are out of date in `p`.
    fn with_stale(mut self, p: &Project) -> Self {
        self.stale = self.groups.iter().map(|g| g.sheets_out_of_date(p)).collect();
        self
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Sheets").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let labels = self
            .groups
            .iter()
            .zip(&self.stale)
            .map(|(g, stale)| match &g.sheets {
                Some(s) if *stale => format!("{} ({}; its {} sheets are out of date and are replaced)", g.name, g.alignment, s.layouts.len()),
                Some(s) => format!("{} ({}; its {} sheets are replaced)", g.name, g.alignment, s.layouts.len()),
                None => format!("{} ({})", g.name, g.alignment),
            })
            .collect();
        let gi = choice_value(&self.values, "group").unwrap_or(0).min(self.groups.len() - 1);
        let ti = choice_value(&self.values, "template").unwrap_or_else(|| TEMPLATES.iter().position(|t| *t == self.groups[gi].template).unwrap_or(0));
        let prefix = text_value(&self.values, "prefix");
        d.with_control(DialogControl::InfoText {
            text: "One layout per view frame: title block, the plan viewport turned to the frame and, for plan & profile, a profile viewport.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "group".into(), label: "View frame group".into(), options: labels, default_index: gi })
        .with_control(DialogControl::Choice { id: "template".into(), label: "Sheet type".into(), options: TEMPLATE_LABELS.iter().map(|s| s.to_string()).collect(), default_index: ti })
        .with_control(super::dialog_rules::options_group_shown(
            vec![
                DialogControl::Text { id: "prefix".into(), label: "Layout prefix".into(), default: prefix.clone() },
                DialogControl::InfoText { text: "Layouts are named <prefix><n>; blank prefix: '<alignment> Sheet '.".into(), align_h: None },
            ],
            self.error.is_some() || !prefix.trim().is_empty(),
        ))
        .submit_label("Create")
    }

    fn line(&self) -> Result<String, String> {
        let v = &self.values;
        let g = &self.groups[choice_value(v, "group").unwrap_or(0).min(self.groups.len() - 1)];
        let t = TEMPLATES[choice_value(v, "template").unwrap_or(0).min(1)];
        let mut out = vec!["RD_SHEETS".to_string(), format!("TEMPLATE={}", t.as_str())];
        // Not trimmed: a prefix's trailing space is part of it.
        let prefix = match v.get("prefix") {
            Some(DialogValue::Text(t)) => t.trim_start().to_string(),
            _ => String::new(),
        };
        if !prefix.is_empty() {
            check_layout_name(&format!("{prefix}1"))?;
            out.push(format!("PREFIX={}", prefix.replace(' ', "_")));
        }
        out.push(g.name.clone());
        if g.sheets.is_some() {
            out.push("REBUILD".into());
        }
        Ok(out.join(" "))
    }
}

impl InteractiveCommand for SheetsDialog {
    fn prompt(&self) -> String {
        "RD_SHEETS  Create sheets:".into()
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
        self.values = values;
        match self.line() {
            Ok(l) => {
                self.closed = true;
                CommandStep::Dispatch(l)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
#[path = "plan_production_tests.rs"]
mod tests;
