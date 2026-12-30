// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRSTYLE`: the project's corridor styles (Civil 3D's Code Set
//! Style): each point code's colour, layer, linetype and visibility, and
//! the region boundaries, region labels and frequency lines a corridor
//! draws. Stored in `<project>/corridor-styles.json`; drawn by
//! [`crate::corrstyle`].

use super::*;
use civil_engine::corridor::CorridorData;
use civil_engine::corridor_style::{default_code, CorridorStyles, Display, Linetype};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const COLOR_HINT: &str = "red, yellow, green, cyan, blue, magenta, white, bylayer, a number 1-255, or default";
const LINETYPE_HINT: &str = "continuous, dashed, hidden, center, dashdot, dot, phantom, or default";
/// The three display switches: key, dialog label.
const SWITCHES: [(&str, &str); 3] = [
    ("REGIONS", "Region boundaries (a line across the corridor at each region's start and end)"),
    ("REGIONLABELS", "Region labels (assembly and stations)"),
    ("SECTIONS", "Frequency lines (a line across each station)"),
];

/// A display switch as typed: on, off, or (for a corridor) back to the
/// project's value.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Switch {
    On,
    Off,
    Follow,
}

/// What a `CODE=` block changes; `Some(None)` is "back to the default".
#[derive(Debug, Clone, Default, PartialEq)]
struct CodeEdit {
    color: Option<Option<i16>>,
    layer: Option<Option<String>>,
    linetype: Option<Option<Linetype>>,
    visible: Option<bool>,
}

#[derive(Debug, Default, PartialEq)]
struct StyleArgs {
    /// The corridor as typed; empty when none was named.
    corridor: String,
    default: bool,
    list: bool,
    codes: Vec<(String, CodeEdit)>,
    switches: [Option<Switch>; 3],
    /// `HATCH=on|off`: the plan hatch of the corridor (or every one).
    hatch: Option<bool>,
}

impl StyleArgs {
    /// Nothing but (maybe) a corridor: the dialog.
    fn bare(&self) -> bool {
        !self.default && !self.list && self.codes.is_empty() && self.switches.iter().all(Option::is_none) && self.hatch.is_none()
    }
}

fn is_default(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "default" | "-" | "")
}

/// A code's own layer as typed: `None` for the corridor feature line layer
/// (`default`, `-`, or its name). Another Civil-OCS layer is refused, and
/// so is a name a layer cannot have.
fn layer_arg(v: &str) -> Result<Option<String>, String> {
    let v = v.trim();
    if is_default(v) || v.eq_ignore_ascii_case(crate::sview::LAYER_CORR_FEAT) {
        return Ok(None);
    }
    if v.chars().count() > 255 || v.chars().any(|c| c.is_control() || c.is_whitespace() || "<>/\\\":;?*|=,'`".contains(c)) {
        return Err(format!("LAYER: '{v}' is not a layer name (no spaces or any of < > / \\ \" : ; ? * | = , ' `)"));
    }
    if draw::LAYER_COLORS.iter().any(|(l, _)| l.eq_ignore_ascii_case(v)) {
        return Err(format!("LAYER: '{v}' is a Civil-OCS layer for other objects; give the code a layer of its own (C-CORR-FEAT-<code>, say)"));
    }
    Ok(Some(v.to_owned()))
}

fn switch_arg(key: &str, v: &str) -> Result<Switch, String> {
    if is_default(v) || v.eq_ignore_ascii_case("project") {
        return Ok(Switch::Follow);
    }
    super::surface_objects::parse_on_off(key, v).map(|on| if on { Switch::On } else { Switch::Off })
}

/// Read the typed line. `CODE=` starts a code; the `COLOR=`, `LAYER=`,
/// `LINETYPE=` and `VISIBLE=` after it are that code's.
fn parse_args(args: &str) -> Result<StyleArgs, String> {
    let mut out = StyleArgs::default();
    let mut name: Vec<&str> = Vec::new();
    for tok in args.split_whitespace() {
        let Some((key, v)) = tok.split_once('=').filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic())) else {
            match tok.to_ascii_uppercase().as_str() {
                "DEFAULT" => out.default = true,
                "LIST" => out.list = true,
                _ => name.push(tok),
            }
            continue;
        };
        let key = key.to_ascii_uppercase();
        if key == "CODE" {
            let code = v.trim();
            if code.is_empty() {
                return Err("CODE: name the code (CODE=ETW)".into());
            }
            out.codes.push((code.to_owned(), CodeEdit::default()));
            continue;
        }
        if let Some(i) = SWITCHES.iter().position(|(k, _)| *k == key) {
            out.switches[i] = Some(switch_arg(&key, v)?);
            continue;
        }
        if key == "HATCH" {
            out.hatch = Some(super::surface_objects::parse_on_off("HATCH", v)?);
            continue;
        }
        if !matches!(key.as_str(), "COLOR" | "COLOUR" | "LAYER" | "LINETYPE" | "VISIBLE") {
            return Err(format!("Unknown option {key}= (CODE, COLOR, LAYER, LINETYPE, VISIBLE, REGIONS, REGIONLABELS, SECTIONS, HATCH, DEFAULT, LIST)"));
        }
        let Some((_, edit)) = out.codes.last_mut() else {
            return Err(format!("{key}= needs its code first: CODE=<code> {key}={v}"));
        };
        match key.as_str() {
            "COLOR" | "COLOUR" => {
                edit.color = Some(if is_default(v) { None } else { Some(draw::parse_color(v).ok_or_else(|| format!("COLOR: '{v}' is not a colour ({COLOR_HINT})"))?) });
            }
            "LAYER" => edit.layer = Some(layer_arg(v)?),
            "LINETYPE" => {
                edit.linetype =
                    Some(if is_default(v) { None } else { Some(Linetype::parse(v).ok_or_else(|| format!("LINETYPE: '{v}' is not a linetype ({LINETYPE_HINT})"))?) });
            }
            _ => edit.visible = Some(super::surface_objects::parse_on_off("VISIBLE", v)?),
        }
    }
    out.corridor = name.join(" ");
    Ok(out)
}

/// Apply the typed changes: to `corridor`'s own switches when one is
/// named, else to the project's. Codes are always the project's. A value
/// equal to the built-in one is stored as "not set".
fn apply_args(styles: &mut CorridorStyles, corridor: Option<&str>, a: &StyleArgs) {
    if a.default {
        match corridor {
            Some(c) => styles.set_overrides(c, Default::default()),
            None => styles.reset(),
        }
    }
    for (code, edit) in &a.codes {
        let (color, linetype) = default_code(code);
        styles.set_code(code, |c| {
            if let Some(v) = edit.color {
                c.color = v.filter(|v| *v != color);
            }
            if let Some(v) = &edit.layer {
                c.layer = v.clone();
            }
            if let Some(v) = edit.linetype {
                c.linetype = v.filter(|v| *v != linetype);
            }
            if let Some(v) = edit.visible {
                c.visible = (!v).then_some(false);
            }
        });
    }
    let on = |s: Switch| s == Switch::On;
    match corridor {
        Some(c) => {
            let mut o = styles.overrides(c);
            let own = |s: Option<Switch>, old: Option<bool>| match s {
                None => old,
                Some(Switch::Follow) => None,
                Some(s) => Some(on(s)),
            };
            o.regions = own(a.switches[0], o.regions);
            o.region_labels = own(a.switches[1], o.region_labels);
            o.sections = own(a.switches[2], o.sections);
            styles.set_overrides(c, o);
        }
        None => {
            let d = &mut styles.display;
            for (s, field) in a.switches.iter().zip([&mut d.regions, &mut d.region_labels, &mut d.sections]) {
                if let Some(s) = s {
                    // The built-in value of every switch is on.
                    *field = *s != Switch::Off;
                }
            }
        }
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

fn switch_values(d: Display) -> [bool; 3] {
    [d.regions, d.region_labels, d.sections]
}

/// One code as the list and the dialog's table show it: code, colour,
/// layer, linetype, visible.
fn code_row(styles: &CorridorStyles, code: &str) -> [String; 5] {
    let r = styles.resolve(code);
    [
        code.to_owned(),
        draw::color_text(r.color),
        r.layer.unwrap_or_else(|| crate::sview::LAYER_CORR_FEAT.to_owned()),
        r.linetype.name().to_owned(),
        on_off(r.visible).to_owned(),
    ]
}

/// The codes of the project: the style's own, then the code library's.
fn project_codes(p: &Project, styles: &CorridorStyles) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in styles.codes.keys().cloned().chain(crate::corrstyle::known_codes(p, styles)) {
        if !out.iter().any(|c| civil_engine::corridor_style::code_key(c) == civil_engine::corridor_style::code_key(&code)) {
            out.push(code);
        }
    }
    out
}

/// The codes of one corridor's feature lines (it is built from the
/// project's files; nothing is written).
fn corridor_codes_of(p: &Project, c: &CorridorData, styles: &CorridorStyles) -> Result<Vec<String>, String> {
    let sections = super::corridor::corridor_sections(p, c)?;
    Ok(crate::corrstyle::codes_of(&sections, &crate::corrstyle::known_codes(p, styles)))
}

/// The style as the command line lists it.
fn list_lines(p: &Project, styles: &CorridorStyles, corridor: Option<&CorridorData>) -> Vec<String> {
    let [r, l, s] = switch_values(styles.display).map(on_off);
    let mut out = vec![format!("  Corridor styles of '{}': REGIONS={r} REGIONLABELS={l} SECTIONS={s}", p.name)];
    let codes = match corridor {
        Some(c) => {
            let o = styles.overrides(&c.name);
            let d = switch_values(styles.display_of(&c.name));
            let part = |i: usize, own: Option<bool>| format!("{}={}{}", SWITCHES[i].0, on_off(d[i]), if own.is_some() { " (its own)" } else { "" });
            out.push(format!(
                "  Corridor '{}': {} {} {} plan hatch {} ({})",
                c.name,
                part(0, o.regions),
                part(1, o.region_labels),
                part(2, o.sections),
                styles.hatch_of(&c.name).typed(),
                ribbon_path("RD_CORRHATCH")
            ));
            corridor_codes_of(p, c, styles).unwrap_or_else(|e| {
                out.push(format!("  '{}' can't be built ({e}); the codes below are the project's.", c.name));
                project_codes(p, styles)
            })
        }
        None => project_codes(p, styles),
    };
    if codes.is_empty() {
        out.push("  No codes yet: name a corridor to list its codes.".into());
        return out;
    }
    out.push("  CODE: COLOR LAYER LINETYPE VISIBLE".into());
    for code in codes {
        let [code, color, layer, linetype, visible] = code_row(styles, &code);
        let set = if styles.code(&code).is_some() { "  (set)" } else { "" };
        out.push(format!("  {code}: {color} {layer} {linetype} {visible}{set}"));
    }
    out
}

/// Redraw the plan of each of `names` that is drawn here with the stored
/// styles: (redrawn, not redrawn with the reason). One undo step.
fn redraw_styled(host: &mut dyn HostApi, p: &Project, names: &[String]) -> (usize, Vec<String>) {
    let styles = p.corridor_styles();
    let layers = crate::corrstyle::layers(&styles);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    let drawn = draw::drawn_names(host, &layers, "CORR");
    let all = p.corridors();
    let (mut n, mut failed) = (0, Vec::new());
    for c in all.iter().filter(|c| names.iter().any(|n| n.eq_ignore_ascii_case(&c.name)) && drawn.iter().any(|d| d.eq_ignore_ascii_case(&c.name))) {
        // Built first: a corridor that can't be built keeps its drawing.
        let sections = match super::corridor::corridor_sections(p, c) {
            Ok(s) => s,
            Err(e) => {
                failed.push(format!("'{}' ({e})", c.name));
                continue;
            }
        };
        if n == 0 {
            host.push_undo(&undo_cmd("RD_CORRSTYLE"));
            draw::ensure_layers(host);
        }
        let tag = Tag::corridor(&c.name);
        draw::erase_tagged(host, &layers, &tag);
        let drawing = crate::corrstyle::corridor_drawing(&sections, &crate::corrstyle::DrawStyle::of(p, c));
        crate::corrstyle::ensure(host, &drawing);
        draw::add_tagged(host, drawing.entities, &tag);
        n += 1;
    }
    if n > 0 {
        host.bump_geometry();
        host.set_dirty();
    }
    (n, failed)
}

/// `RD_CORRSTYLE [corridor] [CODE=<code> [COLOR=<c>] [LAYER=<l>]
/// [LINETYPE=<t>] [VISIBLE=on|off]]... [REGIONS=on|off] [REGIONLABELS=on|off]
/// [SECTIONS=on|off] [DEFAULT] [LIST]`: the project's corridor styles.
/// `CODE=` starts a code and the options after it are that code's; codes are
/// styled for every corridor. The three switches are the project's, or
/// with a corridor named that corridor's own (`=default` goes back to the
/// project's). `DEFAULT` resets the codes and the project's switches (with
/// a corridor: its own switches). Corridors drawn here are redrawn in one
/// undo step. Bare, or with only a corridor, a dialog.
pub fn corr_style(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        corr_style_in(host, &p, args)
    });
}

fn corr_style_in(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let a = parse_args(args)?;
    let corridors = p.corridors();
    let corridor = match a.corridor.is_empty() {
        true => None,
        false => {
            let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
            Some(&corridors[find_named(&names, &a.corridor).ok_or_else(|| format!("No corridor '{}'", a.corridor))?])
        }
    };
    if a.bare() {
        let shown = match corridor {
            Some(c) => 1 + corridors.iter().position(|o| o.name == c.name).unwrap_or(0),
            // The only corridor's codes are the ones worth showing.
            None if corridors.len() == 1 => 1,
            None => 0,
        };
        host.start_interactive(crate::commands::polished(Box::new(CorrStyleDialog::new(p, shown))));
        return Ok(());
    }
    let before = p.corridor_styles();
    let mut after = before.clone();
    apply_args(&mut after, corridor.map(|c| c.name.as_str()), &a);
    // HATCH=on|off: off hides the plan hatch; on brings back the top
    // shapes when it was off and keeps a chosen set.
    let hatched: Vec<String> = match (a.hatch, corridor) {
        (None, _) => Vec::new(),
        (Some(_), Some(c)) => vec![c.name.clone()],
        (Some(_), None) => corridors.iter().map(|c| c.name.clone()).collect(),
    };
    for n in &hatched {
        let show = match (a.hatch, after.hatch_of(n)) {
            (Some(false), _) => civil_engine::corridor_style::HatchShow::None,
            (_, civil_engine::corridor_style::HatchShow::None) => civil_engine::corridor_style::HatchShow::Top,
            (_, kept) => kept,
        };
        after.set_hatch(n, show);
    }
    for line in list_lines(p, &after, corridor) {
        host.push_output(&line);
    }
    if after == before {
        return Ok(());
    }
    p.save_corridor_styles(&after)?;
    // The codes and the project's switches are every corridor's; a
    // corridor's own switches are its own.
    let everyone = after.codes != before.codes || after.display != before.display;
    let names: Vec<String> = match corridor {
        Some(c) if !everyone => vec![c.name.clone()],
        _ => corridors.iter().map(|c| c.name.clone()).collect(),
    };
    let (n, failed) = redraw_styled(host, p, &names);
    for f in &failed {
        host.push_output(&format!("  Corridor {f} was not redrawn."));
    }
    host.push_info(&format!("Civil-OCS: corridor styles saved; redrew {n_corridor}.", n_corridor = plural(n, "corridor")));
    Ok(())
}

/// The bare `RD_CORRSTYLE` dialog: the project's style or one corridor's,
/// a table of codes (colour, layer, linetype, visible) and the three
/// switches. OK dispatches only what changed; nothing changed dispatches
/// `LIST`. Choosing another entry first refills the fields from it, as the
/// host can't refresh them itself. A bad value reopens it with the error
/// and the values as given.
struct CorrStyleDialog {
    p: Project,
    styles: CorridorStyles,
    corridors: Vec<CorridorData>,
    /// 0 = the project; 1 and up, a corridor.
    shown: usize,
    /// The codes table as shown: what "changed" is measured against.
    base: Vec<[String; 5]>,
    /// The table as typed, kept on a refusal.
    rows: Vec<Vec<String>>,
    switches: [bool; 3],
    default: bool,
    note: Option<String>,
    error: Option<String>,
    closed: bool,
}

impl CorrStyleDialog {
    fn new(p: &Project, shown: usize) -> Self {
        let corridors = p.corridors();
        let mut d = Self {
            p: p.clone(),
            styles: p.corridor_styles(),
            shown: 0,
            corridors,
            base: Vec::new(),
            rows: Vec::new(),
            switches: [true; 3],
            default: false,
            note: None,
            error: None,
            closed: false,
        };
        d.refill(shown);
        d
    }

    /// Fill the fields from the project's style or a corridor's, dropping
    /// anything typed.
    fn refill(&mut self, shown: usize) {
        self.shown = shown.min(self.corridors.len());
        self.note = None;
        let codes = match self.shown {
            0 => project_codes(&self.p, &self.styles),
            i => {
                let c = &self.corridors[i - 1];
                corridor_codes_of(&self.p, c, &self.styles).unwrap_or_else(|e| {
                    self.note = Some(format!("'{}' can't be built ({e}); the codes shown are the project's.", c.name));
                    project_codes(&self.p, &self.styles)
                })
            }
        };
        self.base = codes.iter().map(|c| code_row(&self.styles, c)).collect();
        self.rows = self.base.iter().map(|r| r.to_vec()).collect();
        self.switches = switch_values(match self.shown {
            0 => self.styles.display,
            i => self.styles.display_of(&self.corridors[i - 1].name),
        });
        self.default = false;
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Corridor Styles").width(560.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
        }
        if !self.corridors.is_empty() {
            let mut options = vec!["Project (all corridors)".to_owned()];
            options.extend(self.corridors.iter().map(|c| c.name.clone()));
            d = d.with_control(DialogControl::Choice { id: "corridor".into(), label: "Style of:".into(), options, default_index: self.shown });
        }
        let what = match self.shown {
            0 => "The codes of the project's code library and the ones already styled; add a row for another code. The three switches below apply to every corridor without its own.".to_owned(),
            i => format!(
                "The codes of '{}'. A code's style is the project's: it changes in every corridor. The three switches below are this corridor's own. Choosing another entry shows its values.",
                self.corridors[i - 1].name
            ),
        };
        d = d.with_control(DialogControl::InfoText { text: what, align_h: None });
        if let Some(n) = &self.note {
            d = d.with_control(DialogControl::InfoText { text: n.clone(), align_h: None });
        }
        d = d
            .with_control(DialogControl::Table {
                id: "codes".into(),
                label: Some("Feature lines by code".into()),
                headers: ["Code", "Colour", "Layer", "Linetype", "Visible"].map(String::from).to_vec(),
                rows: self.rows.clone(),
                allow_add: true,
                allow_delete: false,
            })
            .with_control(DialogControl::InfoText {
                text: format!("Colour: {COLOR_HINT}. Linetype: {LINETYPE_HINT}. Layer: default is C-CORR-FEAT. Visible: on or off."),
                align_h: None,
            });
        for ((key, label), on) in SWITCHES.iter().zip(self.switches) {
            d = d.with_control(DialogControl::Checkbox { id: key.to_ascii_lowercase(), label: (*label).into(), default: on });
        }
        let reset = if self.shown == 0 { "Reset every code and the switches to the built-in styles (then apply the changes above)" } else { "Back to the project's switches (then apply the changes above)" };
        d.with_control(DialogControl::Checkbox { id: "default".into(), label: reset.into(), default: self.default }).submit_label("Save")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index <= self.corridors.len() && *index != self.shown {
                self.refill(*index);
                let what = if *index == 0 { "the project's style".to_owned() } else { format!("the style of '{}'", self.corridors[*index - 1].name) };
                return Err(format!("the fields now show {what}; save again to change it"));
            }
        }
        if let Some(DialogValue::Table(rows)) = values.get("codes") {
            self.rows = rows.clone();
        }
        for (i, (key, _)) in SWITCHES.iter().enumerate() {
            if let Some(DialogValue::Bool(b)) = values.get(&key.to_ascii_lowercase()) {
                self.switches[i] = *b;
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("default") {
            self.default = *b;
        }
        let mut toks: Vec<String> = Vec::new();
        if self.shown > 0 {
            let name = &self.corridors[self.shown - 1].name;
            let names: Vec<&str> = self.corridors.iter().map(|c| c.name.as_str()).collect();
            // The token must read back as this corridor, and not as a keyword.
            let token = carried_token(name)
                .filter(|t| find_named(&names, t) == Some(self.shown - 1) && parse_args(t).is_ok_and(|a| a.corridor == *t))
                .ok_or_else(|| format!("'{name}': the typed line can't carry this corridor's name; rename it first"))?;
            toks.push(token);
        }
        if self.default {
            toks.push("DEFAULT".into());
        }
        // What a reset leaves is what the rows and switches are measured
        // against, so a row left as shown is re-stated after DEFAULT only
        // when the reset would change it.
        let mut base = self.styles.clone();
        let corridor = (self.shown > 0).then(|| self.corridors[self.shown - 1].name.clone());
        if self.default {
            apply_args(&mut base, corridor.as_deref(), &StyleArgs { default: true, ..Default::default() });
        }
        for row in &self.rows {
            let cell = |i: usize| row.get(i).map_or("", |s| s.trim());
            let code = cell(0);
            if code.is_empty() {
                if (1..5).any(|i| !cell(i).is_empty()) {
                    return Err("a row has values but no code".into());
                }
                continue;
            }
            if code.contains('=') {
                return Err(format!("'{code}': a code can't hold '='"));
            }
            let now = code_row(&base, code);
            // Each cell as the list would show it; an emptied cell is "back
            // to the default".
            let (color, linetype) = default_code(code);
            let wanted = [
                match cell(1) {
                    v if is_default(v) => draw::color_text(color),
                    v => draw::color_text(draw::parse_color(v).ok_or_else(|| format!("{code}: '{v}' is not a colour ({COLOR_HINT})"))?),
                },
                layer_arg(cell(2)).map_err(|e| format!("{code}: {e}"))?.unwrap_or_else(|| crate::sview::LAYER_CORR_FEAT.to_owned()),
                match cell(3) {
                    v if is_default(v) => linetype.name().to_owned(),
                    v => Linetype::parse(v).ok_or_else(|| format!("{code}: '{v}' is not a linetype ({LINETYPE_HINT})"))?.name().to_owned(),
                },
                match cell(4) {
                    "" => "on".to_owned(),
                    v => on_off(super::surface_objects::parse_on_off("VISIBLE", v).map_err(|e| format!("{code}: {e}"))?).to_owned(),
                },
            ];
            let mut part = Vec::new();
            for (i, key) in ["COLOR", "LAYER", "LINETYPE", "VISIBLE"].into_iter().enumerate() {
                if !wanted[i].eq_ignore_ascii_case(&now[i + 1]) {
                    part.push(format!("{key}={}", wanted[i]));
                }
            }
            if !part.is_empty() {
                toks.push(format!("CODE={} {}", code.split_whitespace().collect::<Vec<_>>().join("_"), part.join(" ")));
            }
        }
        let shown = switch_values(match &corridor {
            Some(c) => base.display_of(c),
            None => base.display,
        });
        for (i, (key, _)) in SWITCHES.iter().enumerate() {
            if self.switches[i] != shown[i] {
                toks.push(format!("{key}={}", on_off(self.switches[i])));
            }
        }
        if toks.len() == usize::from(self.shown > 0) {
            toks.push("LIST".into());
        }
        let args = toks.join(" ");
        // Refused here is refused there: check the line as the command will.
        parse_args(&args)?;
        Ok(format!("RD_CORRSTYLE {args}"))
    }
}

impl InteractiveCommand for CorrStyleDialog {
    /// Hunt (pattern 1): the codes and switches follow the entry chosen, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["corridor"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_CORRSTYLE  {e}. Fix the values:"),
            None => "RD_CORRSTYLE  Corridor styles:".into(),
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
    use civil_engine::corridor_style::COLOR_BYLAYER;

    #[test]
    fn the_typed_line_reads_codes_switches_and_the_corridor() {
        let a = parse_args("Main Road CODE=ETW COLOR=red LAYER=C-CORR-FEAT-ETW code=CL linetype=Dashed visible=off REGIONS=off sections=default LIST").unwrap();
        assert_eq!(a.corridor, "Main Road");
        assert!(a.list && !a.default && !a.bare());
        assert_eq!(a.codes.len(), 2);
        assert_eq!(a.codes[0], ("ETW".into(), CodeEdit { color: Some(Some(1)), layer: Some(Some("C-CORR-FEAT-ETW".into())), ..Default::default() }));
        assert_eq!(a.codes[1], ("CL".into(), CodeEdit { linetype: Some(Some(Linetype::Dashed)), visible: Some(false), ..Default::default() }));
        assert_eq!(a.switches, [Some(Switch::Off), None, Some(Switch::Follow)]);
        assert!(parse_args("Main_Road").unwrap().bare());
        assert!(parse_args("").unwrap().bare());
        let back = parse_args("CODE=ETW COLOR=default LAYER=- LINETYPE=default").unwrap();
        assert_eq!(back.codes[0].1, CodeEdit { color: Some(None), layer: Some(None), linetype: Some(None), visible: None });
        assert_eq!(parse_args("CODE=ETW LAYER=c-corr-feat").unwrap().codes[0].1.layer, Some(None));
        for (bad, why) in [
            ("COLOR=red", "needs its code first"),
            ("CODE=ETW COLOR=pink", "not a colour"),
            ("CODE=ETW LINETYPE=wavy", "not a linetype"),
            ("CODE=ETW LAYER=C-ALIGN", "for other objects"),
            ("CODE=ETW LAYER=a*b", "not a layer name"),
            ("CODE=ETW VISIBLE=maybe", "VISIBLE"),
            ("REGIONS=maybe", "REGIONS"),
            ("WIDTH=3", "Unknown option"),
            ("CODE=", "name the code"),
        ] {
            let e = parse_args(bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn changes_apply_to_the_project_or_the_corridor() {
        let mut s = CorridorStyles::default();
        apply_args(&mut s, None, &parse_args("CODE=ETW COLOR=red CODE=CL COLOR=red LINETYPE=center VISIBLE=on REGIONS=off").unwrap());
        // CL red and center are the built-in values: nothing is stored.
        assert_eq!(s.codes.keys().collect::<Vec<_>>(), ["ETW"]);
        assert_eq!(s.resolve("ETW").color, 1);
        assert!(!s.display.regions && s.display.region_labels);
        // A corridor's own switch, and back to the project's.
        apply_args(&mut s, Some("Main Road"), &parse_args("x REGIONS=on SECTIONS=off").unwrap());
        let d = s.display_of("Main Road");
        assert!(d.regions && !d.sections && !s.display_of("Other").regions);
        apply_args(&mut s, Some("Main Road"), &parse_args("x REGIONS=default").unwrap());
        assert!(!s.display_of("Main Road").regions && !s.display_of("Main Road").sections);
        apply_args(&mut s, Some("Main Road"), &parse_args("x DEFAULT").unwrap());
        assert!(s.corridors.is_empty() && !s.codes.is_empty(), "a corridor's DEFAULT leaves the codes");
        apply_args(&mut s, None, &parse_args("DEFAULT CODE=DL VISIBLE=off").unwrap());
        assert_eq!(s.codes.keys().collect::<Vec<_>>(), ["DL"]);
        assert!(s.display.regions);
        assert_eq!(code_row(&s, "Odd"), ["Odd", "bylayer", "C-CORR-FEAT", "continuous", "on"]);
        assert_eq!(s.resolve("Odd").color, COLOR_BYLAYER);
        assert_eq!(code_row(&s, "DL")[4], "off");
    }
}
