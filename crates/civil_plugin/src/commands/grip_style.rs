// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_GRIPSTYLE`: the grip size and colours, as a dialog instead of four
//! `SETVAR`s (user, 2026-11-26: "the grips are setvar something from ocs
//! but it's annoying"). The values are OCS's own system variables
//! (GRIPSIZE, GRIPCOLOR, GRIPHOVER, GRIPHOT), set through the host's command
//! line, so OCS keeps them in its settings for every drawing and plugin;
//! Civil-OCS stores nothing.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::CommandRequest;

const CMD: &str = "RD_GRIPSTYLE";

/// OCS's limits and defaults (`SETVAR GRIPSIZE`: 1 to 25, 5; colours 0 =
/// the theme's, else an AutoCAD colour index).
const SIZE_RANGE: (u8, u8) = (1, 25);
const DEFAULT: Grips = Grips { size: 5, color: 0, hover: 0, hot: 0 };

/// The four grip variables.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Grips {
    size: u8,
    color: u8,
    hover: u8,
    hot: u8,
}

/// The colours offered by name, as (ACI, name). 0 is the theme's colour.
const COLOURS: [(u8, &str); 11] = [
    (0, "Theme"),
    (1, "Red"),
    (2, "Yellow"),
    (3, "Green"),
    (4, "Cyan"),
    (5, "Blue"),
    (6, "Magenta"),
    (7, "White"),
    (8, "Grey"),
    (30, "Orange"),
    (140, "Sky blue"),
];

fn colour_name(aci: u8) -> String {
    COLOURS.iter().find(|(n, _)| *n == aci).map_or_else(|| format!("Colour {aci}"), |(_, s)| s.to_string())
}

/// A colour typed as a name (any case) or an ACI number 0..=255.
fn colour(key: &str, t: &str) -> Result<u8, String> {
    let t = t.trim();
    if let Some((n, _)) = COLOURS.iter().find(|(_, s)| s.replace(' ', "").eq_ignore_ascii_case(&t.replace(' ', ""))) {
        return Ok(*n);
    }
    t.parse::<u8>().map_err(|_| {
        format!("{key}={t}: give a colour number 0 to 255 (0 = theme) or one of {}", COLOURS.iter().map(|(_, s)| s.replace(' ', "")).collect::<Vec<_>>().join(", "))
    })
}

#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Dialog,
    List,
    Reset,
    /// The variables to change; `None` keeps the current one.
    Set { size: Option<u8>, color: Option<u8>, hover: Option<u8>, hot: Option<u8> },
}

fn parse(args: &str) -> Result<Ask, String> {
    let words: Vec<&str> = args.split_whitespace().collect();
    match words.as_slice() {
        [] => return Ok(Ask::Dialog),
        [w] if w.eq_ignore_ascii_case("LIST") => return Ok(Ask::List),
        [w] if w.eq_ignore_ascii_case("RESET") => return Ok(Ask::Reset),
        _ => {}
    }
    let (mut size, mut color, mut hover, mut hot) = (None, None, None, None);
    for w in words {
        let Some((k, v)) = w.split_once('=') else {
            return Err(format!("'{w}': expected SIZE=, COLOR=, HOVER=, HOT=, LIST or RESET"));
        };
        match k.to_ascii_uppercase().as_str() {
            "SIZE" => {
                let n: u8 = v.parse().map_err(|_| format!("SIZE={v}: a whole number {} to {}", SIZE_RANGE.0, SIZE_RANGE.1))?;
                if !(SIZE_RANGE.0..=SIZE_RANGE.1).contains(&n) {
                    return Err(format!("SIZE={v}: a whole number {} to {}", SIZE_RANGE.0, SIZE_RANGE.1));
                }
                size = Some(n);
            }
            "COLOR" | "COLOUR" => color = Some(colour("COLOR", v)?),
            "HOVER" => hover = Some(colour("HOVER", v)?),
            "HOT" | "SELECTED" => hot = Some(colour("HOT", v)?),
            other => return Err(format!("{other}=: not a grip setting (SIZE=, COLOR=, HOVER=, HOT=)")),
        }
    }
    Ok(Ask::Set { size, color, hover, hot })
}

/// The values OCS saved last (its `settings.json`, `model_space`); the
/// defaults when it can't be read. Only for showing: the host is the one
/// that applies them.
fn saved() -> Grips {
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    dir.and_then(|d| std::fs::read_to_string(d.join("OpenCADStudio").join("settings.json")).ok()).map_or(DEFAULT, |t| from_settings(&t))
}

fn from_settings(text: &str) -> Grips {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return DEFAULT;
    };
    let ms = &v["model_space"];
    let get = |k: &str, d: u8| ms[k].as_u64().and_then(|n| u8::try_from(n).ok()).unwrap_or(d);
    Grips { size: get("grip_size", DEFAULT.size), color: get("grip_color", DEFAULT.color), hover: get("grip_hover", DEFAULT.hover), hot: get("grip_hot", DEFAULT.hot) }
}

fn describe(g: Grips) -> String {
    format!("size {}, colour {}, under the cursor {}, picked {}", g.size, colour_name(g.color), colour_name(g.hover), colour_name(g.hot))
}

/// Set one variable through the host's command line.
fn setvar(host: &mut dyn HostApi, var: &str, value: u8) -> Result<(), String> {
    match host.run_command(CommandRequest::RunQuiet { line: format!("SETVAR {var} {value}") }) {
        Ok(o) if o.status == "completed" => Ok(()),
        Ok(o) => {
            let _ = host.run_command(CommandRequest::Cancel);
            Err(format!("OCS left SETVAR {var} waiting ({})", o.prompt))
        }
        Err(e) => Err(format!("OCS refused SETVAR {var}: {e}")),
    }
}

pub fn grip_style(host: &mut dyn HostApi, args: &str) {
    let ask = match parse(args) {
        Ok(a) => a,
        Err(e) => return host.push_error(&format!("Civil-OCS: {CMD}: {e}")),
    };
    let now = saved();
    let want = match ask {
        Ask::Dialog => return host.start_interactive(crate::commands::polished(Box::new(GripDialog { now, closed: false }))),
        Ask::List => return host.push_info(&format!("Civil-OCS: grips: {} (OCS's GRIPSIZE, GRIPCOLOR, GRIPHOVER, GRIPHOT).", describe(now))),
        Ask::Reset => DEFAULT,
        Ask::Set { size, color, hover, hot } => {
            Grips { size: size.unwrap_or(now.size), color: color.unwrap_or(now.color), hover: hover.unwrap_or(now.hover), hot: hot.unwrap_or(now.hot) }
        }
    };
    for (var, v) in [("GRIPSIZE", want.size), ("GRIPCOLOR", want.color), ("GRIPHOVER", want.hover), ("GRIPHOT", want.hot)] {
        if let Err(e) = setvar(host, var, v) {
            return host.push_error(&format!("Civil-OCS: {CMD}: {e}; grips not all changed."));
        }
    }
    host.push_info(&format!("Civil-OCS: grips now {} (kept by OCS for every drawing).", describe(want)));
}

/// The bare dialog: size and the three colours, as they are now. OK
/// dispatches the typed form.
struct GripDialog {
    now: Grips,
    closed: bool,
}

impl GripDialog {
    fn colours(&self, v: u8) -> (Vec<String>, usize) {
        let mut opts: Vec<String> = COLOURS.iter().map(|(_, s)| s.to_string()).collect();
        let i = match COLOURS.iter().position(|(n, _)| *n == v) {
            Some(i) => i,
            None => {
                opts.push(colour_name(v));
                opts.len() - 1
            }
        };
        (opts, i)
    }

    fn def(&self) -> DialogDef {
        let colour = |id: &str, label: &str, v: u8| {
            let (options, default_index) = self.colours(v);
            DialogControl::Choice { id: id.into(), label: label.into(), options, default_index }
        };
        DialogDef::new("Grip Style")
            .width(380.0)
            .with_control(DialogControl::Number {
                id: "size".into(),
                label: format!("Size (pixels, {} to {})", SIZE_RANGE.0, SIZE_RANGE.1),
                default: f64::from(self.now.size),
                min: Some(f64::from(SIZE_RANGE.0)),
                max: Some(f64::from(SIZE_RANGE.1)),
                step: Some(1.0),
            })
            .with_control(colour("color", "Colour", self.now.color))
            .with_control(colour("hover", "Under the cursor", self.now.hover))
            .with_control(colour("hot", "Picked", self.now.hot))
            .with_control(DialogControl::Checkbox { id: "reset".into(), label: "Reset to OCS's defaults (size 5, theme colours)".into(), default: false })
            .submit_label("Apply")
    }

    fn line(&self, values: &std::collections::HashMap<String, DialogValue>) -> String {
        if matches!(values.get("reset"), Some(DialogValue::Bool(true))) {
            return format!("{CMD} RESET");
        }
        let size = match values.get("size") {
            Some(DialogValue::Number(x)) if x.is_finite() => (x.round() as i64).clamp(i64::from(SIZE_RANGE.0), i64::from(SIZE_RANGE.1)) as u8,
            Some(DialogValue::Text(t)) => t.trim().parse().unwrap_or(self.now.size),
            _ => self.now.size,
        };
        let pick = |id: &str, v: u8| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => COLOURS.get(*index).map_or(v, |(n, _)| *n),
            _ => v,
        };
        format!("{CMD} SIZE={size} COLOR={} HOVER={} HOT={}", pick("color", self.now.color), pick("hover", self.now.hover), pick("hot", self.now.hot))
    }
}

impl InteractiveCommand for GripDialog {
    fn prompt(&self) -> String {
        format!("{CMD}  Grip style:")
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.def())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.closed = true;
        match response {
            DialogResponse::Submitted(values) => CommandStep::Dispatch(self.line(&values)),
            _ => CommandStep::Done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn typed_forms() {
        assert_eq!(parse("").unwrap(), Ask::Dialog);
        assert_eq!(parse("list").unwrap(), Ask::List);
        assert_eq!(parse("RESET").unwrap(), Ask::Reset);
        assert_eq!(parse("SIZE=9 COLOR=green HOT=1").unwrap(), Ask::Set { size: Some(9), color: Some(3), hover: None, hot: Some(1) });
        assert_eq!(parse("hover=SkyBlue").unwrap(), Ask::Set { size: None, color: None, hover: Some(140), hot: None });
        assert!(parse("SIZE=30").unwrap_err().contains("1 to 25"));
        assert!(parse("COLOR=pink").unwrap_err().contains("0 to 255"));
        assert!(parse("BIG").unwrap_err().contains("SIZE="));
    }

    #[test]
    fn reads_what_ocs_saved() {
        let g = from_settings(r#"{"settings":{"block_editor":{"grip_size":8}},"model_space":{"grip_size":7,"grip_color":3,"grip_hot":1,"grip_hover":0}}"#);
        assert_eq!(g, Grips { size: 7, color: 3, hover: 0, hot: 1 });
        assert_eq!(from_settings("not json"), DEFAULT);
        assert_eq!(describe(g), "size 7, colour Green, under the cursor Theme, picked Red");
    }

    #[test]
    fn dialog_dispatches_the_typed_form() {
        let mut d = GripDialog { now: Grips { size: 5, color: 77, hover: 0, hot: 0 }, closed: false };
        let def = d.modal_dialog().unwrap();
        // A colour not in the list is offered as itself, chosen.
        assert!(format!("{def:?}").contains("Colour 77"));
        let v: HashMap<String, DialogValue> = [
            ("size".to_string(), DialogValue::Number(10.0)),
            ("hot".to_string(), DialogValue::Choice { index: 1, text: "Red".into() }),
            ("color".to_string(), DialogValue::Choice { index: COLOURS.len(), text: "Colour 77".into() }),
        ]
        .into();
        match d.on_dialog_response(DialogResponse::Submitted(v)) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_GRIPSTYLE SIZE=10 COLOR=77 HOVER=0 HOT=1"),
            s => panic!("{s:?}"),
        }
        assert!(d.modal_dialog().is_none());
        let mut d = GripDialog { now: DEFAULT, closed: false };
        let v: HashMap<String, DialogValue> = [("reset".to_string(), DialogValue::Bool(true))].into();
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::Dispatch(l) if l == "RD_GRIPSTYLE RESET"));
    }
}
