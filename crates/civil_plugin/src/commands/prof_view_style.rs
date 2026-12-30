// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_PROFVIEWSTYLE`: a profile view's own title, grid colour and text
//! height, saved with the view (WP13, first slice).

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_PROFVIEWSTYLE`'s style options as the typed form reads them: the
/// outer `None` keeps the view's value, `Some(None)` restores the default.
#[derive(Debug, Clone, Default, PartialEq)]
struct StyleOptions {
    /// `VIEW=`, as typed ([`find_named`] reads it).
    view: Option<String>,
    title: Option<Option<String>>,
    grid_color: Option<Option<i16>>,
    text_height: Option<Option<f64>>,
    sta_tick: Option<Option<f64>>,
    elev_tick: Option<Option<f64>>,
    stagger: Option<bool>,
    /// `HMAJOR=`, `HMINOR=`, `VMAJOR=`, `VMINOR=`.
    hmajor: Option<Option<f64>>,
    hminor: Option<Option<f64>>,
    vmajor: Option<Option<f64>>,
    vminor: Option<Option<f64>>,
}

impl StyleOptions {
    /// Whether any style value (not the view) was given.
    fn any(&self) -> bool {
        self.title.is_some() || self.grid_color.is_some() || self.text_height.is_some() || self.sta_tick.is_some() || self.elev_tick.is_some() || self.stagger.is_some()
            || self.hmajor.is_some() || self.hminor.is_some() || self.vmajor.is_some() || self.vminor.is_some()
    }
}

/// `opts` as `RD_PROFVIEWSTYLE` reads them. Shared with
/// [`ViewStyleDialog`], so its line reads as the typed form does.
fn style_options(opts: &[(String, String)]) -> Result<StyleOptions, String> {
    let mut out = StyleOptions::default();
    for (k, x) in opts {
        match k.as_str() {
            "VIEW" => {
                if x.is_empty() {
                    return Err("VIEW= needs the view's name".into());
                }
                out.view = Some(x.clone());
            }
            "TITLE" => {
                out.title = Some(if x == "-" {
                    None
                } else if x.is_empty() {
                    return Err("TITLE= needs the title's text, or - for the default".into());
                } else {
                    // Spaces ride as `_`, as names do.
                    let t = x.replace('_', " ").trim().to_owned();
                    if t.is_empty() {
                        return Err("TITLE= needs the title's text, or - for the default (underscores alone make a blank title)".into());
                    }
                    Some(t)
                })
            }
            "GRIDCOLOR" => {
                out.grid_color = Some(match x.to_ascii_uppercase().as_str() {
                    "BYLAYER" => None,
                    _ => Some(
                        x.parse::<i16>()
                            .ok()
                            .filter(|c| (1..=255).contains(c))
                            .ok_or_else(|| format!("GRIDCOLOR={x}: write an AutoCAD colour index 1-255, or BYLAYER"))?,
                    ),
                })
            }
            "TEXT" => {
                out.text_height = Some(if x == "-" {
                    None
                } else {
                    Some(x.parse::<f64>().ok().filter(|h| h.is_finite() && *h > 0.0).ok_or_else(|| format!("TEXT={x}: needs a height above 0, or -"))?)
                })
            }
            "STATICK" | "ELEVTICK" => {
                let v = if x == "-" {
                    None
                } else {
                    Some(x.parse::<f64>().ok().filter(|h| h.is_finite() && *h > 0.0).ok_or_else(|| format!("{k}={x}: needs a spacing above 0, or -"))?)
                };
                if k == "STATICK" { out.sta_tick = Some(v) } else { out.elev_tick = Some(v) }
            }
            "HMAJOR" | "HMINOR" | "VMAJOR" | "VMINOR" => {
                let min = crate::pview::MIN_GRID;
                let v = if x == "-" {
                    None
                } else {
                    Some(x.parse::<f64>().ok().filter(|h| h.is_finite() && *h >= min).ok_or_else(|| format!("{k}={x}: needs a spacing of at least {min} m, or -"))?)
                };
                match k.as_str() {
                    "HMAJOR" => out.hmajor = Some(v),
                    "HMINOR" => out.hminor = Some(v),
                    "VMAJOR" => out.vmajor = Some(v),
                    _ => out.vminor = Some(v),
                }
            }
            "STAGGER" => {
                out.stagger = Some(match x.to_ascii_uppercase().as_str() {
                    "ON" => true,
                    "OFF" => false,
                    _ => return Err(format!("STAGGER={x}: write on or off")),
                })
            }
            _ => return Err(format!("Unknown option '{k}' (VIEW, TITLE, GRIDCOLOR, TEXT, STATICK, ELEVTICK, STAGGER, HMAJOR, HMINOR, VMAJOR, VMINOR, LIST)")),
        }
    }
    // Both given: the minor must fall between the majors.
    for (major, minor, mk, nk) in [(out.hmajor, out.hminor, "HMAJOR", "HMINOR"), (out.vmajor, out.vminor, "VMAJOR", "VMINOR")] {
        if let (Some(Some(m)), Some(Some(n))) = (major, minor) {
            minor_below(n, m, nk, &format!("{mk}={m}"))?;
        }
    }
    Ok(out)
}

/// A minor grid step must be smaller than its major step (`major_name`
/// says where the major comes from), so its lines fall between the majors.
fn minor_below(minor: f64, major: f64, minor_key: &str, major_name: &str) -> Result<(), String> {
    if minor >= major - 1e-9 {
        return Err(format!("{minor_key}={minor} must be smaller than the major spacing ({major_name}): minor lines go between the majors"));
    }
    Ok(())
}

/// A view's major/minor grid as LIST prints it.
fn grid_text(v: &crate::pview::ProfileView) -> String {
    let major = |set: Option<f64>, step: f64, grid: &str| set.map_or_else(|| format!("{step} ({grid})"), |m| format!("{m}"));
    let minor = |m: Option<f64>| m.map_or_else(|| "none".to_owned(), |m| format!("{m}"));
    format!(
        "station grid major {} minor {}, elevation grid major {} minor {}",
        major(v.hmajor, v.hgrid, "HGRID"),
        minor(v.hminor),
        major(v.vmajor, v.vgrid, "VGRID"),
        minor(v.vminor)
    )
}

/// `text` as one word of the typed line: spaces as `_`. `None` when no word
/// can hold it (empty, `=`, `#`, or whitespace the line splits on besides
/// spaces). Whether the line reads the text back as given is checked after
/// it is built.
fn carried_text(text: &str) -> Option<String> {
    let holds = !text.is_empty() && !text.contains(['=', '#']) && !text.chars().any(|c| c.is_whitespace() && c != ' ');
    holds.then(|| text.replace(' ', "_"))
}

/// `RD_PROFVIEWSTYLE <alignment> [VIEW=<view>] [TITLE=<text>|-]
/// [GRIDCOLOR=<ACI 1-255>|BYLAYER] [TEXT=<height>|-] [LIST]`: a view's own
/// style, saved with it in the project. `TITLE=` replaces the
/// `<alignment> (vertical scale ×<vexag>)` title over the grid (`-` restores
/// it), `GRIDCOLOR=` colours the grid lines (`BYLAYER` for the layer's) and
/// `TEXT=` sets the view's text height (`-` the label set's). `VIEW=` picks
/// one of the alignment's views; without it all of them are styled. `LIST`
/// lists the views and their styles. A view drawn in this drawing is
/// redrawn, all in one undo step. Bare, it opens [`ViewStyleDialog`].
pub fn prof_view_style(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            if p.profile_views().is_empty() {
                return Err("No profile views. Make one with RD_PROFILEVIEW.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(ViewStyleDialog::from_project(&p))));
            return Ok(());
        }
        run_view_style(host, &p, args)
    });
}

/// A view's style as LIST and the change report print it.
fn style_line(v: &crate::pview::ProfileView, set_height: f64) -> String {
    let title = match &v.title {
        Some(t) => format!("\"{t}\""),
        None => format!("\"{}\" (default)", v.title_text()),
    };
    let color = v.grid_color.map_or_else(|| "BYLAYER".to_owned(), |c| c.to_string());
    let height = v.text_height.map_or_else(|| format!("{set_height} (label set)"), |h| format!("{h}"));
    let tick = |t: Option<f64>, d: &str| t.map_or_else(|| d.to_owned(), |t| format!("{t}"));
    format!(
        "  '{}': title {title}, grid colour {color}, text height {height}, station labels {}, elevation labels {}, stagger {}, {}",
        v.name,
        tick(v.sta_tick, if v.hmajor.is_some() { "every major line" } else { "label set major" }),
        tick(v.elev_tick, "every major grid line"),
        if v.stagger { "on" } else { "off" },
        grid_text(v)
    )
}

/// [`prof_view_style`]'s body on project `p`, as the typed form.
fn run_view_style(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_PROFVIEWSTYLE names the view with VIEW=; it takes no pick.".into());
    }
    let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    let (alignment, list) = split_flag(&rest, "LIST", aligns.iter().map(String::as_str));
    if alignment.is_empty() {
        return Err("Name the alignment: RD_PROFVIEWSTYLE <alignment> [VIEW=<view>] [TITLE=<text>|-] [GRIDCOLOR=<ACI 1-255>|BYLAYER] [TEXT=<height>|-] [STATICK=<m>|-] [ELEVTICK=<m>|-] [STAGGER=on|off] [HMAJOR=<m>|-] [HMINOR=<m>|-] [VMAJOR=<m>|-] [VMINOR=<m>|-] [LIST].".into());
    }
    let changes = style_options(&opts)?;
    if list && changes.any() {
        return Err("LIST lists the views: give it without TITLE=, GRIDCOLOR=, TEXT=, STATICK=, ELEVTICK=, STAGGER=, HMAJOR=, HMINOR=, VMAJOR= or VMINOR=.".into());
    }
    if !list && !changes.any() {
        return Err("Nothing to set: give TITLE=, GRIDCOLOR=, TEXT=, STATICK=, ELEVTICK=, STAGGER=, HMAJOR=, HMINOR=, VMAJOR= or VMINOR=, or LIST.".into());
    }
    // The stored spelling, so the views' alignment matches.
    let alignment = p.alignment(&alignment)?.name.unwrap_or(alignment);
    let mut views = p.profile_views();
    let mine: Vec<usize> = (0..views.len()).filter(|&i| views[i].alignment.eq_ignore_ascii_case(&alignment)).collect();
    if mine.is_empty() {
        return Err(format!("Alignment '{alignment}' has no profile views. Make one with RD_PROFILEVIEW."));
    }
    let chosen: Vec<usize> = match &changes.view {
        None => mine,
        Some(name) => {
            let names: Vec<&str> = mine.iter().map(|&i| views[i].name.as_str()).collect();
            let k = find_named(&names, name).ok_or_else(|| format!("No profile view named '{name}' of '{alignment}' (views: {}).", names.join(", ")))?;
            vec![mine[k]]
        }
    };
    // The label set is the view's alignment's, not the project's.
    let set_height = p.label_set_for_unscaled(&alignment).text_height;
    if list {
        for &i in &chosen {
            host.push_output(&style_line(&views[i], set_height));
        }
        host.push_info(&format!("Civil-OCS: {} of '{alignment}'.", plural(chosen.len(), "profile view")));
        return Ok(());
    }
    let mut changed: Vec<String> = Vec::new();
    for &i in &chosen {
        let v = &mut views[i];
        let key = |v: &crate::pview::ProfileView| (v.title.clone(), v.grid_color, v.text_height, v.sta_tick, v.elev_tick, v.stagger, [v.hmajor, v.hminor, v.vmajor, v.vminor]);
        let before = key(v);
        if let Some(t) = &changes.title {
            v.title = t.clone();
        }
        if let Some(c) = changes.grid_color {
            v.grid_color = c;
        }
        if let Some(h) = changes.text_height {
            v.text_height = h;
        }
        if let Some(t) = changes.sta_tick {
            v.sta_tick = t;
        }
        if let Some(t) = changes.elev_tick {
            v.elev_tick = t;
        }
        if let Some(b) = changes.stagger {
            v.stagger = b;
        }
        for (set, field) in [(changes.hmajor, &mut v.hmajor), (changes.hminor, &mut v.hminor), (changes.vmajor, &mut v.vmajor), (changes.vminor, &mut v.vminor)] {
            if let Some(x) = set {
                *field = x;
            }
        }
        // With the view's own values filled in, a minor must still fall
        // under its major (HMAJOR=, else the view's HGRID=). Nothing is
        // saved when one doesn't.
        if let Some(n) = v.hminor {
            let from = v.hmajor.map_or_else(|| format!("the view's HGRID={}", v.hgrid), |m| format!("HMAJOR={m}"));
            minor_below(n, v.h_major(), "HMINOR", &format!("'{}': {from}", v.name))?;
        }
        if let Some(n) = v.vminor {
            let from = v.vmajor.map_or_else(|| format!("the view's VGRID={}", v.vgrid), |m| format!("VMAJOR={m}"));
            minor_below(n, v.v_major(), "VMINOR", &format!("'{}': {from}", v.name))?;
        }
        if key(v) != before {
            changed.push(v.name.clone());
        }
    }
    if changed.is_empty() {
        let names: Vec<String> = chosen.iter().map(|&i| format!("'{}'", views[i].name)).collect();
        host.push_info(&format!("Civil-OCS: nothing changed: {}.", names.join(", ")));
        return Ok(());
    }
    p.save_profile_views(&views)?;
    // The views drawn here, redrawn in one undo group.
    let drawn: Vec<&crate::pview::ProfileView> =
        views.iter().filter(|v| changed.iter().any(|n| n.eq_ignore_ascii_case(&v.name)) && super::profile::view_drawn(host, &v.name)).collect();
    let mut redrawn = 0;
    if !drawn.is_empty() {
        host.push_undo(&undo_cmd("RD_PROFVIEWSTYLE"));
        draw::ensure_layers(host);
        redrawn = super::profile::redraw_view_list(host, p, &drawn);
        host.bump_geometry();
        host.set_dirty();
    }
    for v in views.iter().filter(|v| changed.iter().any(|n| n.eq_ignore_ascii_case(&v.name))) {
        host.push_output(&style_line(v, set_height));
    }
    let note = match (drawn.len(), redrawn) {
        (0, _) => " (not drawn here)".to_owned(),
        (d, r) if d != r => format!(", {r} of {d} redrawn"),
        (d, _) => format!(", {d} redrawn"),
    };
    host.push_info(&format!("Civil-OCS: styled {} of '{alignment}'{note}.", plural(changed.len(), "view")));
    Ok(())
}

/// Which step of the bare `RD_PROFVIEWSTYLE` dialog is showing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// With two or more views: pick the view first, so the next step's
    /// boxes can show that view's saved style (`Next`). One view skips
    /// this step, since its style is the only one to show.
    PickView,
    /// The view's title, grid colour and text height.
    Values,
}

/// The bare `RD_PROFVIEWSTYLE` dialog: pick a view, then its title, grid
/// colour and text height. Apply dispatches the typed line and picks nothing.
struct ViewStyleDialog {
    /// The project's views, to choose from.
    views: Vec<crate::pview::ProfileView>,
    /// Per view (same order): its alignment's label-set text height, the
    /// default the blank field means.
    set_heights: Vec<f64>,
    /// Index into `views`.
    chosen: usize,
    step: Step,
    /// The title as typed; blank is the default.
    title: String,
    /// The grid colour as typed; blank is BYLAYER.
    grid_color: String,
    /// The text height as typed; blank is the label set's.
    text_height: String,
    /// Station / elevation label spacing as typed; blank is the default.
    sta_tick: String,
    elev_tick: String,
    /// The checkbox.
    stagger: bool,
    /// Major/minor grid spacing as typed (H stations, V elevations); blank
    /// is the default (major: the view's grid; minor: none).
    hmajor: String,
    hminor: String,
    vmajor: String,
    vminor: String,
    error: Option<String>,
    /// After OK: the line to dispatch; the dialog then stays shut.
    line: Option<String>,
}

impl ViewStyleDialog {
    fn from_project(p: &Project) -> Self {
        let views = p.profile_views();
        let views_heights: Vec<f64> = views.iter().map(|v| p.label_set_for_unscaled(&v.alignment).text_height).collect();
        // One view needs no choice: its style is the only one to show.
        let step = if views.len() >= 2 { Step::PickView } else { Step::Values };
        let mut d = Self {
            views,
            set_heights: views_heights,
            chosen: 0,
            step,
            title: String::new(),
            grid_color: String::new(),
            text_height: String::new(),
            sta_tick: String::new(),
            elev_tick: String::new(),
            stagger: false,
            hmajor: String::new(),
            hminor: String::new(),
            vmajor: String::new(),
            vminor: String::new(),
            error: None,
            line: None,
        };
        // The fields start as the chosen view has them saved.
        d.copy_view_fields();
        d
    }

    /// Fill the boxes from the chosen view's saved style.
    fn copy_view_fields(&mut self) {
        if let Some(v) = self.views.get(self.chosen) {
            self.title = v.title.clone().unwrap_or_default();
            self.grid_color = v.grid_color.map_or_else(|| "BYLAYER".into(), |c| c.to_string());
            self.text_height = v.text_height.map_or_else(String::new, |h| format!("{h}"));
            self.sta_tick = v.sta_tick.map_or_else(String::new, |h| format!("{h}"));
            self.elev_tick = v.elev_tick.map_or_else(String::new, |h| format!("{h}"));
            self.stagger = v.stagger;
            let f = |x: Option<f64>| x.map_or_else(String::new, |h| format!("{h}"));
            (self.hmajor, self.hminor, self.vmajor, self.vminor) = (f(v.hmajor), f(v.hminor), f(v.vmajor), f(v.vminor));
        }
    }

    fn options(&self) -> Vec<String> {
        self.views.iter().map(|v| format!("{} ({})", v.name, v.alignment)).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Profile View Style").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        if self.step == Step::PickView {
            // Only the choice: the boxes come once the view is known, so
            // they can show its saved style rather than another's.
            return d
                .with_control(DialogControl::InfoText { text: "Choose the view to style: the next step shows its saved style.".into(), align_h: None })
                .with_control(DialogControl::Choice { id: "view".into(), label: "View:".into(), options: self.options(), default_index: self.chosen })
                .submit_label("Next");
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        let of = self.views.get(self.chosen).map_or_else(String::new, |v| format!("Profile view '{}' of '{}'. ", v.name, v.alignment));
        let grid = self.views.get(self.chosen).map_or((0.0, 0.0), |v| (v.hgrid, v.vgrid));
        d.with_control(DialogControl::InfoText {
            text: format!(
                "{of}The view's own style, saved with it: the title over the grid (blank: <alignment> (vertical scale ×<vexag>)), \
                 the grid lines' colour (blank: BYLAYER), and the text height (blank: the label set's, {}). \
                 The view is redrawn here if it is drawn, in one undo step.",
                self.set_heights.get(self.chosen).copied().unwrap_or_default()
            ),
            align_h: None,
        })
        .with_control(text("title", "Title over the grid:", &self.title))
        .with_control(text("grid_color", "Grid colour (1-255 or BYLAYER):", &self.grid_color))
        .with_control(text("text_height", "Text height (blank: label set):", &self.text_height))
        .with_control(text("sta_tick", "Station labels every (blank: label set's major):", &self.sta_tick))
        .with_control(text("elev_tick", "Elevation labels every (blank: every major grid line):", &self.elev_tick))
        .with_control(DialogControl::Checkbox { id: "stagger".into(), label: "Stagger overlapping station labels".into(), default: self.stagger })
        .with_control(text("hmajor", &format!("Station grid major, labelled (blank: HGRID {}):", grid.0), &self.hmajor))
        .with_control(text("hminor", "Station grid minor, unlabelled (blank: none):", &self.hminor))
        .with_control(text("vmajor", &format!("Elevation grid major, labelled (blank: VGRID {}):", grid.1), &self.vmajor))
        .with_control(text("vminor", "Elevation grid minor, unlabelled (blank: none):", &self.vminor))
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// typed form would refuse (or read them otherwise).
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("view") {
            if *index < self.views.len() {
                self.chosen = *index;
            }
        }
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(x)) => x.to_string(),
            _ => String::new(),
        };
        (self.title, self.grid_color, self.text_height) = (text("title"), text("grid_color"), text("text_height"));
        (self.sta_tick, self.elev_tick) = (text("sta_tick"), text("elev_tick"));
        (self.hmajor, self.hminor, self.vmajor, self.vminor) = (text("hmajor"), text("hminor"), text("vmajor"), text("vminor"));
        if let Some(DialogValue::Bool(b)) = values.get("stagger") {
            self.stagger = *b;
        }
        let v = self.views.get(self.chosen).ok_or("there are no profile views")?;
        let align = carried_token(&v.alignment).ok_or_else(|| format!("'{}': the typed line can't carry this alignment's name", v.alignment))?;
        let view = carried_token(&v.name).ok_or_else(|| format!("'{}': the typed line can't carry this view's name", v.name))?;
        // The boxes as the typed options.
        let title = if self.title.is_empty() {
            "-".to_owned()
        } else {
            carried_text(&self.title).ok_or_else(|| format!("'{}': the typed line can't carry this title (no = or #; spaces only)", self.title))?
        };
        let color = if self.grid_color.is_empty() { "BYLAYER".to_owned() } else { self.grid_color.clone() };
        let height = if self.text_height.is_empty() { "-".to_owned() } else { self.text_height.clone() };
        let dash = |s: &str| if s.is_empty() { "-".to_owned() } else { s.to_owned() };
        let opts = vec![
            ("VIEW".to_owned(), view.clone()),
            ("TITLE".to_owned(), title),
            ("GRIDCOLOR".to_owned(), color),
            ("TEXT".to_owned(), height),
            ("STATICK".to_owned(), if self.sta_tick.is_empty() { "-".to_owned() } else { self.sta_tick.clone() }),
            ("ELEVTICK".to_owned(), if self.elev_tick.is_empty() { "-".to_owned() } else { self.elev_tick.clone() }),
            ("STAGGER".to_owned(), if self.stagger { "on" } else { "off" }.to_owned()),
            ("HMAJOR".to_owned(), dash(&self.hmajor)),
            ("HMINOR".to_owned(), dash(&self.hminor)),
            ("VMAJOR".to_owned(), dash(&self.vmajor)),
            ("VMINOR".to_owned(), dash(&self.vminor)),
        ];
        // Read back as the typed form does, so the line carries the values
        // exactly (`_` and `-` included).
        let read = style_options(&opts)?;
        let num = |s: &str| if s.is_empty() { None } else { s.parse::<f64>().ok() };
        let intended = StyleOptions {
            view: Some(view.clone()),
            title: Some(if self.title.is_empty() { None } else { Some(self.title.clone()) }),
            grid_color: Some(if self.grid_color.is_empty() { None } else { self.grid_color.parse::<i16>().ok() }),
            text_height: Some(if self.text_height.is_empty() { None } else { self.text_height.parse::<f64>().ok() }),
            sta_tick: Some(if self.sta_tick.is_empty() { None } else { self.sta_tick.parse::<f64>().ok() }),
            elev_tick: Some(if self.elev_tick.is_empty() { None } else { self.elev_tick.parse::<f64>().ok() }),
            stagger: Some(self.stagger),
            hmajor: Some(num(&self.hmajor)),
            hminor: Some(num(&self.hminor)),
            vmajor: Some(num(&self.vmajor)),
            vminor: Some(num(&self.vminor)),
        };
        if read != intended {
            return Err("the typed line can't carry these values exactly (no = or #; a _ reads as a space)".into());
        }
        // A minor against the view's grid (blank major) is refused here,
        // as the typed form would, so the dialog stays open with it.
        if let Some(n) = read.hminor.flatten() {
            minor_below(n, read.hmajor.flatten().unwrap_or(v.hgrid), "HMINOR", &format!("the station major, blank: HGRID {}", v.hgrid))?;
        }
        if let Some(n) = read.vminor.flatten() {
            minor_below(n, read.vmajor.flatten().unwrap_or(v.vgrid), "VMINOR", &format!("the elevation major, blank: VGRID {}", v.vgrid))?;
        }
        Ok(line(&["RD_PROFVIEWSTYLE", &align, &opts_text(&opts)]))
    }
}

impl InteractiveCommand for ViewStyleDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFVIEWSTYLE  {e}. Fix the values:"),
            None => "RD_PROFVIEWSTYLE  Profile view style:".into(),
        }
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    /// Enter keeps the dialog while it is open, and just ends after OK.
    fn on_enter(&mut self) -> CommandStep {
        if self.line.is_some() { CommandStep::Done } else { CommandStep::NeedPoint }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.line.is_none().then(|| self.dialog())
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            // Cancel writes nothing, whichever step it is on.
            return CommandStep::Done;
        };
        if self.step == Step::PickView {
            // Next: show the chosen view's saved style, not the first one's.
            if let Some(DialogValue::Choice { index, .. }) = values.get("view") {
                if *index < self.views.len() {
                    self.chosen = *index;
                }
            }
            self.copy_view_fields();
            self.error = None;
            self.step = Step::Values;
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.line = Some(line.clone());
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
    use civil_engine::alignment::build::from_pis;
    use civil_engine::alignment::build::Pi;
    use civil_engine::Point;
    use ocs_plugin_api::host::codec::entities::Text;
    use ocs_plugin_api::host::codec::types::Color;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;

    /// A drawing plus CIVIL records: enough for the command's entity writes
    /// and its redraw.
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        undos: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), output: Vec::new(), undos: Vec::new() }
        }

        /// The entities carrying `tag`.
        fn tagged(&self, tag: &Tag) -> Vec<EntityType> {
            self.doc
                .entities()
                .filter(|e| Tag::read(self, e.common().handle).is_some_and(|t| &t == tag))
                .cloned()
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
        fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
            Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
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
    }

    fn temp(tag: &str) -> Project {
        crate::project::tests::temp_project(tag)
    }

    /// A 400 m straight alignment "A" from station 1+000 with a ground
    /// profile, and views "V" and "Other".
    fn project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = temp(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let eg = ProfileData {
            name: "EG".into(),
            alignment: "A".into(),
            desc: None,
            source: Source::Surface { surface: "S".into(), offset: 0.0 },
            pvis: vec![Pvi::new(1000.0, 100.0), Pvi::new(1400.0, 100.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        p.save_profile(&eg).unwrap();
        p.save_profile_views(&[crate::pview::ProfileView::new("V", "A", [0.0, 0.0]), crate::pview::ProfileView::new("Other", "A", [0.0, -100.0])]).unwrap();
        p
    }

    /// Run the typed form, for the tests that expect it to succeed.
    fn run(host: &mut TestHost, p: &Project, args: &str) {
        run_view_style(host, p, args).unwrap();
    }

    #[test]
    fn options_read_as_written() {
        let opts = |s: &str| style_options(&split_args(s).0);
        let o = opts("VIEW=Main_View TITLE=Route_Profile GRIDCOLOR=3 TEXT=2.5").unwrap();
        assert_eq!(o.view.as_deref(), Some("Main_View"));
        assert_eq!(o.title, Some(Some("Route Profile".into())));
        assert_eq!(o.grid_color, Some(Some(3)));
        assert_eq!(o.text_height, Some(Some(2.5)));
        let o = opts("TITLE=- GRIDCOLOR=byLayer TEXT=-").unwrap();
        assert!(o.any(), "all three are given");
        assert_eq!((o.title, o.grid_color, o.text_height), (Some(None), Some(None), Some(None)));
        assert!(opts("GRIDCOLOR=0").is_err(), "ACI is 1-255");
        assert!(opts("GRIDCOLOR=256").is_err());
        assert!(opts("GRIDCOLOR=red").is_err());
        assert!(opts("TEXT=0").is_err());
        assert!(opts("TEXT=abc").is_err());
        assert!(opts("TITLE=").is_err());
        assert!(opts("TITLE=_").is_err(), "underscores alone are a blank title");
        assert_eq!(opts("TITLE=_Route_").unwrap().title, Some(Some("Route".into())));
        assert!(opts("VIEW=").is_err());
        assert!(opts("COLOR=3").is_err(), "unknown option");
    }

    #[test]
    fn styles_save_with_the_view_and_redraw_it() {
        let p = project("viewstyle-set");
        let v = p.profile_views()[0].clone();
        let mut host = TestHost::new();
        // Drawn here, so it is redrawn.
        super::super::profile::draw_profile_view(&mut host, &p, &v).unwrap();
        host.undos.clear();
        run(&mut host, &p, "A VIEW=V TITLE=Route_Profile GRIDCOLOR=3 TEXT=2.5");

        let saved = p.profile_views();
        let v = &saved[0];
        assert_eq!(v.title.as_deref(), Some("Route Profile"));
        assert_eq!(v.grid_color, Some(3));
        assert_eq!(v.text_height, Some(2.5));
        assert_eq!((saved[1].title.as_deref(), saved[1].grid_color, saved[1].text_height), (None, None, None), "only the named view changed");
        assert_eq!(host.undos, ["View Style"], "one undo step");

        let es = host.tagged(&Tag::profile_view("V"));
        let line_colors: Vec<Color> = es
            .iter()
            .filter_map(|e| match e {
                EntityType::Line(l) if l.common.layer == crate::pview::LAYER_PROF_GRID => Some(l.common.color),
                _ => None,
            })
            .collect();
        assert!(!line_colors.is_empty(), "the grid was redrawn");
        assert!(line_colors.iter().all(|c| *c == Color::from_index(3)), "every grid line takes GRIDCOLOR: {line_colors:?}");
        // The profiles keep their own colour (EG red): GRIDCOLOR colours the grid only.
        assert!(es.iter().all(|e| match e {
            EntityType::LwPolyline(p) => p.common.color == Color::from_index(crate::pview::EG_COLOR),
            _ => true,
        }));
        let texts: Vec<&Text> = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert!(texts.iter().any(|t| t.value == "Route Profile" && (t.height - 3.75).abs() < 1e-9), "the title text, 1.5 text heights");
        let labels: Vec<&&Text> = texts.iter().filter(|t| t.value != "Route Profile").collect();
        assert!(!labels.is_empty(), "station and elevation labels");
        assert!(labels.iter().all(|t| (t.height - 2.5).abs() < 1e-9), "TEXT= is the view's text height: {:?}", labels.iter().map(|t| t.height).collect::<Vec<_>>());
    }

    #[test]
    fn a_views_profile_lines_carry_the_profile_name_and_erase_with_their_view() {
        let p = project("viewstyle-profile-tags");
        let views = p.profile_views();
        let (v, other) = (views[0].clone(), views[1].clone());
        assert_eq!((v.name.as_str(), other.name.as_str()), ("V", "Other"));
        let mut host = TestHost::new();
        super::super::profile::draw_profile_view(&mut host, &p, &v).unwrap();
        super::super::profile::draw_profile_view(&mut host, &p, &other).unwrap();

        // The view's own entity keeps PVIEW; the ground line does not
        // (EG is a surface profile, so it is drawn on C-PROF-EG).
        let on_eg = |e: &EntityType| e.common().layer == crate::pview::LAYER_PROF_EG;
        let own = host.tagged(&Tag::profile_view("V"));
        assert!(own.iter().any(|e| matches!(e, EntityType::Line(_))), "the grid is the view's own");
        assert!(!own.iter().any(on_eg), "the profile line is not tagged as the view");
        for name in ["V", "Other"] {
            let lines = host.tagged(&Tag::profile(name, "EG"));
            assert!(!lines.is_empty() && lines.iter().all(on_eg), "each view's copy is tagged with that view and the profile: {name}");
        }

        // Drawing again replaces the lines, it doesn't double them.
        let before = host.tagged(&Tag::profile("V", "EG")).len();
        super::super::profile::draw_profile_view(&mut host, &p, &v).unwrap();
        assert_eq!(host.tagged(&Tag::profile("V", "EG")).len(), before);

        // A line tagged with a profile the project no longer holds goes
        // with the view too: the erase follows the view, not a profile list.
        let mut line = ocs_plugin_api::host::codec::entities::Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        line.common.layer = crate::pview::LAYER_PROF_EG.into();
        let stale = host.add_entity(EntityType::Line(line));
        host.write_record(stale, Tag::profile("V", "Gone").record());

        // Erasing one view takes its copy and leaves the other's.
        super::super::profile::erase_profile_view(&mut host, &v.name);
        assert!(host.doc.get_entity(stale).is_none(), "a line of a profile that is gone still goes with its view");
        assert!(host.tagged(&Tag::profile("V", "EG")).is_empty());
        assert!(host.tagged(&Tag::profile_view("V")).is_empty());
        assert!(!host.tagged(&Tag::profile("Other", "EG")).is_empty(), "another view's copy stays");
        assert!(!host.tagged(&Tag::profile_view("Other")).is_empty());
    }

    #[test]
    fn an_undrawn_view_keeps_the_style_for_later() {
        let p = project("viewstyle-undrawn");
        let mut host = TestHost::new();
        run(&mut host, &p, "A VIEW=V GRIDCOLOR=11");
        assert!(host.undos.is_empty(), "nothing to undo: no drawing edits");
        assert!(host.tagged(&Tag::profile_view("V")).is_empty(), "not drawn here");
        assert_eq!(p.profile_views()[0].grid_color, Some(11));

        // RD_PROFILEDRAW later draws it with the style.
        let mut host = TestHost::new();
        super::super::profile::redraw_views(&mut host, &p, Some("A")).unwrap();
        let es = host.tagged(&Tag::profile_view("V"));
        assert!(es.iter().any(|e| match e {
            EntityType::Line(l) if l.common.layer == crate::pview::LAYER_PROF_GRID => l.common.color == Color::from_index(11),
            _ => false,
        }));
    }

    #[test]
    fn no_view_names_all_the_alignments_views_and_defaults_restore() {
        let p = project("viewstyle-all");
        let mut host = TestHost::new();
        run(&mut host, &p, "A TITLE=Shared_Title GRIDCOLOR=7 TEXT=1.5");
        assert!(p.profile_views().iter().all(|v| v.title.as_deref() == Some("Shared Title") && v.grid_color == Some(7) && v.text_height == Some(1.5)));
        // `-` and BYLAYER restore the defaults.
        run(&mut host, &p, "A TITLE=- GRIDCOLOR=BYLAYER TEXT=-");
        assert!(p.profile_views().iter().all(|v| v.title.is_none() && v.grid_color.is_none() && v.text_height.is_none()));
        // Nothing changed: said so, and no undo step.
        let undos = host.undos.len();
        run(&mut host, &p, "A VIEW=V GRIDCOLOR=BYLAYER");
        assert_eq!(host.undos.len(), undos);
        assert!(host.output.iter().any(|m| m.contains("nothing changed")), "{:?}", host.output);
    }

    #[test]
    fn list_prints_the_views_and_their_styles() {
        let p = project("viewstyle-list");
        let mut host = TestHost::new();
        run(&mut host, &p, "A VIEW=V TITLE=Route GRIDCOLOR=3 TEXT=2.5");
        run(&mut host, &p, "A LIST");
        let out = host.output.join("\n");
        assert!(out.contains("'V': title \"Route\", grid colour 3, text height 2.5"), "{out}");
        assert!(out.contains("'Other': title \"A (vertical scale ×10)\" (default), grid colour BYLAYER, text height 1 (label set)"), "{out}");
        // LIST names one view too.
        host.output.clear();
        run(&mut host, &p, "A VIEW=Other LIST");
        assert!(host.output.join("\n").contains("'Other'"), "{:?}", host.output);
        assert!(!host.output.join("\n").contains("'V'"), "{:?}", host.output);
    }

    /// The default text height is the view's alignment's label set, in LIST
    /// and in the dialog.
    #[test]
    fn the_default_text_height_is_the_alignments_label_set() {
        let p = project("viewstyle-labelset");
        p.save_label_overrides("A", &crate::draw::LabelOverrides { text_height: Some(3.5), ..Default::default() }).unwrap();
        let mut host = TestHost::new();
        run(&mut host, &p, "A LIST");
        assert!(host.output.join("\n").contains("text height 3.5 (label set)"), "{:?}", host.output);
        let d = ViewStyleDialog::from_project(&p);
        assert!(d.set_heights.iter().all(|&h| h == 3.5), "{:?}", d.set_heights);
    }

    /// STATICK=, ELEVTICK=, STAGGER=: saved with the view, redrawn in one
    /// undo step, listed, kept by a re-cut, and set from the dialog.
    #[test]
    fn label_spacing_and_stagger_save_redraw_and_come_from_the_dialog() {
        let p = project("viewstyle-ticks");
        let v = p.profile_views()[0].clone();
        let mut host = TestHost::new();
        super::super::profile::draw_profile_view(&mut host, &p, &v).unwrap();
        host.undos.clear();
        let count = |host: &TestHost| host.tagged(&Tag::profile_view("V")).iter().filter(|e| matches!(e, EntityType::Text(_))).count();
        let before = count(&host);
        run(&mut host, &p, "A VIEW=V STATICK=100 ELEVTICK=5 STAGGER=on");
        let saved = p.profile_views();
        assert_eq!((saved[0].sta_tick, saved[0].elev_tick, saved[0].stagger), (Some(100.0), Some(5.0), true));
        assert_eq!((saved[1].sta_tick, saved[1].elev_tick, saved[1].stagger), (None, None, false), "only the named view");
        assert_eq!(host.undos, ["View Style"]);
        assert!(count(&host) < before, "fewer labels drawn: {} vs {before}", count(&host));
        run(&mut host, &p, "A VIEW=V LIST");
        assert!(host.output.join("\n").contains("station labels 100, elevation labels 5, stagger on"), "{:?}", host.output);

        // A re-cut base takes them over.
        let mut re = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        super::super::profile::carry_style(&mut re, &saved);
        assert_eq!((re.sta_tick, re.elev_tick, re.stagger), (Some(100.0), Some(5.0), true));

        // Back to the defaults.
        run(&mut host, &p, "A VIEW=V STATICK=- ELEVTICK=- STAGGER=off");
        assert_eq!(count(&host), before, "defaults draw as before");

        // The dialog shows and sets them, and picks nothing.
        run(&mut host, &p, "A VIEW=V STATICK=50 STAGGER=on");
        let mut d = ViewStyleDialog::from_project(&p);
        assert_eq!((d.sta_tick.as_str(), d.elev_tick.as_str(), d.stagger), ("50", "", true));
        let mut values = HashMap::new();
        for (k, x) in [("title", ""), ("grid_color", "BYLAYER"), ("text_height", ""), ("sta_tick", "25"), ("elev_tick", "2")] {
            values.insert(k.to_string(), DialogValue::Text(x.into()));
        }
        values.insert("stagger".to_string(), DialogValue::Bool(false));
        let line_out = d.take(&values).unwrap();
        assert_eq!(line_out, "RD_PROFVIEWSTYLE A VIEW=V TITLE=- GRIDCOLOR=BYLAYER TEXT=- STATICK=25 ELEVTICK=2 STAGGER=off HMAJOR=- HMINOR=- VMAJOR=- VMINOR=-");
        run(&mut host, &p, line_out.strip_prefix("RD_PROFVIEWSTYLE ").unwrap());
        let v = &p.profile_views()[0];
        assert_eq!((v.sta_tick, v.elev_tick, v.stagger), (Some(25.0), Some(2.0), false));
        // A bad box keeps the dialog's message and writes nothing.
        values.insert("sta_tick".to_string(), DialogValue::Text("-5".into()));
        assert!(d.take(&values).unwrap_err().contains("above 0"));
    }

    /// HMAJOR/HMINOR/VMAJOR/VMINOR: read, refused when the minor is not
    /// below its major (given or the view's grid), saved, redrawn with
    /// light grey minors, listed, kept by a re-cut, reset with -, and set
    /// from the dialog, whose line reads back as chosen.
    #[test]
    fn major_minor_grid_options() {
        let opts = |s: &str| style_options(&split_args(s).0);
        let o = opts("HMAJOR=50 HMINOR=10 VMAJOR=5 VMINOR=1").unwrap();
        assert_eq!((o.hmajor, o.hminor, o.vmajor, o.vminor), (Some(Some(50.0)), Some(Some(10.0)), Some(Some(5.0)), Some(Some(1.0))));
        assert!(o.any());
        let o = opts("HMAJOR=- VMINOR=-").unwrap();
        assert_eq!((o.hmajor, o.hminor, o.vminor), (Some(None), None, Some(None)));
        for bad in ["HMAJOR=0", "HMINOR=-2", "VMAJOR=abc", "VMINOR=0.001", "HMAJOR=inf"] {
            assert!(opts(bad).unwrap_err().contains("at least 0.01"), "{bad}");
        }
        assert!(opts("HMAJOR=10 HMINOR=10").unwrap_err().contains("smaller than the major"));
        assert!(opts("VMAJOR=5 VMINOR=7").unwrap_err().contains("VMINOR=7"));

        let p = project("viewstyle-majorminor");
        let v = p.profile_views()[0].clone();
        let mut host = TestHost::new();
        super::super::profile::draw_profile_view(&mut host, &p, &v).unwrap();
        host.undos.clear();
        let before = p.profile_views();
        // Against the view's own grid (HGRID 10, VGRID 1) when no major is given.
        let e = run_view_style(&mut host, &p, "A VIEW=V HMINOR=10").unwrap_err();
        assert!(e.contains("HGRID=10"), "{e}");
        assert!(run_view_style(&mut host, &p, "A VIEW=V VMINOR=2").unwrap_err().contains("VGRID=1"));
        assert_eq!(p.profile_views(), before, "a refusal saves nothing");
        assert!(host.undos.is_empty());

        let minor_lines = |host: &TestHost| {
            host.tagged(&Tag::profile_view("V"))
                .iter()
                .filter(|e| matches!(e, EntityType::Line(l) if l.common.layer == crate::pview::LAYER_PROF_GRID && l.common.color == Color::from_index(crate::pview::MINOR_GRID_COLOR)))
                .count()
        };
        assert_eq!(minor_lines(&host), 0);
        run(&mut host, &p, "A VIEW=V HMAJOR=50 HMINOR=10 VMAJOR=5 VMINOR=1");
        let saved = p.profile_views();
        assert_eq!((saved[0].hmajor, saved[0].hminor, saved[0].vmajor, saved[0].vminor), (Some(50.0), Some(10.0), Some(5.0), Some(1.0)));
        assert_eq!(saved[1].hmajor, None, "only the named view");
        assert_eq!(host.undos, ["View Style"]);
        assert!(minor_lines(&host) > 30, "minors drawn: {}", minor_lines(&host));
        // Then a minor alone checks against the saved major.
        run(&mut host, &p, "A VIEW=V HMINOR=25");
        assert!(run_view_style(&mut host, &p, "A VIEW=V HMINOR=50").unwrap_err().contains("HMAJOR=50"));
        host.output.clear();
        run(&mut host, &p, "A VIEW=V LIST");
        let out = host.output.join("\n");
        assert!(out.contains("station labels every major line") && out.contains("station grid major 50 minor 25, elevation grid major 5 minor 1"), "{out}");
        host.output.clear();
        run(&mut host, &p, "A VIEW=Other LIST");
        assert!(host.output.join("\n").contains("station grid major 10 (HGRID) minor none, elevation grid major 1 (VGRID) minor none"), "{:?}", host.output);
        // A re-cut base takes them over.
        let mut re = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        super::super::profile::carry_style(&mut re, &p.profile_views());
        assert_eq!((re.hmajor, re.hminor, re.vmajor, re.vminor), (Some(50.0), Some(25.0), Some(5.0), Some(1.0)));

        // The dialog shows them and its line reads back as chosen.
        let mut d = ViewStyleDialog::from_project(&p);
        assert_eq!((d.hmajor.as_str(), d.hminor.as_str(), d.vmajor.as_str(), d.vminor.as_str()), ("50", "25", "5", "1"));
        let dd = {
            d.step = Step::Values;
            d.dialog()
        };
        for id in ["hmajor", "hminor", "vmajor", "vminor"] {
            assert!(control_id(&dd, id).is_some(), "{id} box");
        }
        let mut values = submitted(&dd);
        values.insert("hmajor".into(), DialogValue::Text("".into()));
        values.insert("hminor".into(), DialogValue::Text("".into()));
        values.insert("vmajor".into(), DialogValue::Text("2".into()));
        values.insert("vminor".into(), DialogValue::Text("0.5".into()));
        let line_out = d.take(&values).unwrap();
        assert!(line_out.ends_with("HMAJOR=- HMINOR=- VMAJOR=2 VMINOR=0.5"), "{line_out}");
        run(&mut host, &p, line_out.strip_prefix("RD_PROFVIEWSTYLE ").unwrap());
        let v = &p.profile_views()[0];
        assert_eq!((v.hmajor, v.hminor, v.vmajor, v.vminor), (None, None, Some(2.0), Some(0.5)));
        // A minor not under the view's grid keeps the dialog open.
        values.insert("hminor".into(), DialogValue::Text("10".into()));
        assert!(d.take(&values).unwrap_err().contains("HGRID 10"));
        values.insert("hminor".into(), DialogValue::Text("".into()));
        values.insert("vminor".into(), DialogValue::Text("3".into()));
        assert!(d.take(&values).unwrap_err().contains("VMINOR=3"));

        // Back to the defaults: the view draws as before, no minors.
        run(&mut host, &p, "A VIEW=V HMAJOR=- HMINOR=- VMAJOR=- VMINOR=-");
        assert_eq!(minor_lines(&host), 0);
        assert_eq!(p.profile_views(), before);
    }

    #[test]
    fn refusals_change_nothing() {
        let p = project("viewstyle-refusals");
        let before = p.profile_views();
        let mut host = TestHost::new();
        let err = |host: &mut TestHost, args: &str| run_view_style(host, &p, args).unwrap_err();
        assert!(err(&mut host, "NoSuch GRIDCOLOR=3").contains("NoSuch"), "unknown alignment");
        assert!(err(&mut host, "A VIEW=Nope GRIDCOLOR=3").contains("No profile view named 'Nope'"));
        assert!(err(&mut host, "A GRIDCOLOR=3 LIST").contains("LIST lists the views"));
        assert!(err(&mut host, "A VIEW=V").contains("Nothing to set"));
        assert!(err(&mut host, "A VIEW=V GRIDCOLOR=999").contains("1-255"));
        assert!(err(&mut host, "A VIEW=V TEXT=0").contains("above 0"));
        assert!(err(&mut host, "A VIEW=V COLOR=3").contains("Unknown option"));
        assert!(err(&mut host, "A VIEW=V STATICK=0").contains("above 0"));
        assert!(err(&mut host, "A VIEW=V ELEVTICK=abc").contains("above 0"));
        assert!(err(&mut host, "A VIEW=V STAGGER=maybe").contains("on or off"));
        assert!(err(&mut host, "A VIEW=V TEXT=3 STAGGER=x").contains("on or off"), "a good value beside a bad one saves nothing");
        assert!(err(&mut host, "A VIEW=V GRIDCOLOR=3 #1F").contains("no pick"));
        assert_eq!(p.profile_views(), before);
        assert!(host.undos.is_empty());
    }

    #[test]
    fn the_dialog_dispatches_the_typed_line_and_picks_nothing() {
        let p = project("viewstyle-dialog");
        let mut d = ViewStyleDialog::from_project(&p);
        assert_eq!((d.chosen, d.grid_color.as_str(), d.text_height.as_str()), (0, "BYLAYER", ""));
        let mut values = HashMap::new();
        values.insert("title".to_string(), DialogValue::Text("Route Profile".into()));
        values.insert("grid_color".to_string(), DialogValue::Text("3".into()));
        values.insert("text_height".to_string(), DialogValue::Text("2.5".into()));
        let line_out = d.take(&values).unwrap();
        assert_eq!(line_out, "RD_PROFVIEWSTYLE A VIEW=V TITLE=Route_Profile GRIDCOLOR=3 TEXT=2.5 STATICK=- ELEVTICK=- STAGGER=off HMAJOR=- HMINOR=- VMAJOR=- VMINOR=-");
        // The typed form reads it back as the dialog showed it.
        let mut host = TestHost::new();
        run(&mut host, &p, line_out.strip_prefix("RD_PROFVIEWSTYLE ").unwrap());
        assert_eq!(p.profile_views()[0].title.as_deref(), Some("Route Profile"));
        assert_eq!((p.profile_views()[0].grid_color, p.profile_views()[0].text_height), (Some(3), Some(2.5)));

        // A title the typed line can't carry exactly keeps the dialog open.
        let mut values = HashMap::new();
        values.insert("title".to_string(), DialogValue::Text("A_B".into()));
        let e = d.take(&values).unwrap_err();
        assert!(e.contains("exactly"), "{e}");
        // Next, then Apply (or Enter) dispatches and picks nothing.
        let mut d = ViewStyleDialog::from_project(&p);
        let step = d.on_dialog_response(DialogResponse::Submitted(submitted(&d.dialog())));
        assert!(matches!(step, CommandStep::NeedPoint), "Next is a step, not Apply: {step:?}");
        let step = d.on_dialog_response(DialogResponse::Submitted(submitted(&d.dialog())));
        assert!(matches!(step, CommandStep::Dispatch(_)), "{step:?}");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(d.modal_dialog().is_none(), "shut after Apply");
    }

    /// The values a host submits when every box is left as shown.
    fn submitted(d: &DialogDef) -> HashMap<String, DialogValue> {
        let mut values = HashMap::new();
        for row in &d.rows {
            for c in &row.controls {
                match c {
                    DialogControl::Choice { id, default_index, .. } => {
                        values.insert(id.clone(), DialogValue::Choice { index: *default_index, text: String::new() });
                    }
                    DialogControl::Text { id, default, .. } => {
                        values.insert(id.clone(), DialogValue::Text(default.clone()));
                    }
                    _ => {}
                }
            }
        }
        values
    }

    /// The dialog's control called `id`, if it has one.
    fn control_id<'a>(d: &'a DialogDef, id: &str) -> Option<&'a DialogControl> {
        d.rows.iter().flat_map(|r| &r.controls).find(|c| c.id() == Some(id))
    }

    #[test]
    fn the_second_views_saved_style_fills_the_boxes_and_survives_an_unchanged_apply() {
        let p = project("viewstyle-dialog-second");
        let mut host = TestHost::new();
        run(&mut host, &p, "A VIEW=Other TITLE=Other_Title GRIDCOLOR=5 TEXT=1.25");
        let before = p.profile_views();

        let mut d = ViewStyleDialog::from_project(&p);
        // With two views the first dialog is the choice alone, and it says
        // "Next": the boxes wait until the view is known.
        let first = d.dialog();
        assert_eq!(first.submit_label, "Next");
        assert!(matches!(control_id(&first, "view"), Some(DialogControl::Choice { .. })));
        assert!(control_id(&first, "title").is_none() && control_id(&first, "grid_color").is_none() && control_id(&first, "text_height").is_none());
        let mut values = submitted(&first);
        values.insert("view".into(), DialogValue::Choice { index: 1, text: String::new() });
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));

        // The second dialog shows Other's saved style, not V's.
        let second = d.dialog();
        assert_eq!(second.submit_label, "Apply");
        assert!(control_id(&second, "view").is_none(), "no choice to change unseen");
        let text_default = |id: &str| match control_id(&second, id) {
            Some(DialogControl::Text { default, .. }) => default.clone(),
            other => panic!("{id} box: {other:?}"),
        };
        assert_eq!(text_default("title"), "Other Title");
        assert_eq!(text_default("grid_color"), "5");
        assert_eq!(text_default("text_height"), "1.25");

        // Leaving every box as shown changes nothing on either view.
        let CommandStep::Dispatch(line_out) = d.on_dialog_response(DialogResponse::Submitted(submitted(&second))) else {
            panic!("Apply dispatches");
        };
        assert!(line_out.contains("VIEW=Other"), "{line_out}");
        run(&mut host, &p, line_out.strip_prefix("RD_PROFVIEWSTYLE ").unwrap());
        assert_eq!(p.profile_views(), before, "Other keeps its style; V stays default");
    }

    #[test]
    fn one_view_skips_the_choice() {
        let p = project("viewstyle-dialog-one");
        p.save_profile_views(&[crate::pview::ProfileView::new("V", "A", [0.0, 0.0])]).unwrap();
        let mut d = ViewStyleDialog::from_project(&p);
        let only = d.dialog();
        assert_eq!(only.submit_label, "Apply", "no Next without a choice to make");
        assert!(control_id(&only, "view").is_none(), "nothing to choose");
        assert!(control_id(&only, "title").is_some());
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(submitted(&only))), CommandStep::Dispatch(_)));
    }

    #[test]
    fn cancel_at_each_step_writes_nothing() {
        let p = project("viewstyle-dialog-cancel");
        let mut host = TestHost::new();
        run(&mut host, &p, "A VIEW=Other TITLE=Other_Title GRIDCOLOR=5 TEXT=1.25");
        let before = p.profile_views();
        // Step one: the view choice.
        let mut d = ViewStyleDialog::from_project(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.line.is_none(), "no line to dispatch");
        // Step two: after Next, the boxes.
        let mut values = submitted(&d.dialog());
        values.insert("view".into(), DialogValue::Choice { index: 1, text: String::new() });
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.line.is_none(), "no line to dispatch");
        assert_eq!(p.profile_views(), before, "Cancel never writes");
    }
}
