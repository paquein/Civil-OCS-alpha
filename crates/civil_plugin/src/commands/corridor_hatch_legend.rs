// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRHATCHLEGEND`: the colour key of a corridor's plan hatches (F3.5,
//! C9). A small table on `C-CORR-LEGD`: a swatch per shape the corridor's
//! plan hatch shows, hatched as in plan, beside the shape's code. Its
//! corner is kept with the corridor's styles, so it is redrawn with the
//! corridor and follows the shapes chosen in **Plan Hatch…** and the
//! colours set in the composer.
//!
//! The flow follows `RD_SURFLEGEND`: the corner is a pick with the
//! legend's frame on the cursor; a dialog comes first only when there is
//! something to ask (which corridor, or move/remove one already placed),
//! and takes the pick itself, so no dialog ever follows a pick.

use super::*;
use crate::corrstyle::{legend_entities, legend_rows, legend_size, legend_title, LAYER_CORR_LEGD};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const USAGE: &str = "RD_CORRHATCHLEGEND [corridor] [AT=<x>,<y>|off]";

/// `AT=`: absent to pick the corner, `Some(None)` for `off`,
/// `Some(Some([n, e]))` to place it; then the corridor's name.
fn parse_args(args: &str) -> Result<(Option<Option<[f64; 2]>>, String), String> {
    let (opts, _, name) = split_args(args);
    let mut at = None;
    for (k, v) in &opts {
        match k.as_str() {
            "AT" if v.eq_ignore_ascii_case("off") => at = Some(None),
            // Typed x,y (easting first, as every typed AT=); a picked point
            // comes back as AT=<x>:<y>. Kept as (northing, easting).
            "AT" => at = Some(Some(at_ne(v)?)),
            _ => return Err(format!("Unknown option '{k}'. {USAGE}")),
        }
    }
    Ok((at, name.trim().to_owned()))
}

/// Why a corridor has nothing to key, with the way out.
fn no_shapes(name: &str) -> String {
    format!("Corridor '{name}' shows no shapes in plan, so there is nothing to key. Choose some with {}.", ribbon_path("RD_CORRHATCH"))
}

/// The legend `name` would get: its rows and the text height.
fn legend_of(p: &Project, name: &str) -> Result<(Vec<crate::corrstyle::LegendRow>, f64), String> {
    let c = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("No corridor '{name}'"))?;
    let sections = super::corridor::corridor_sections(p, &c)?;
    let rows = legend_rows(&sections, &p.corridor_styles().hatch_of(&c.name));
    Ok((rows, p.label_set_for(&c.alignment).text_height))
}

/// The frame the corner pick shows for `name`'s legend, when it can be read.
fn frame_size(p: &Project, name: &str) -> Option<(f64, f64)> {
    let (rows, h) = legend_of(p, name).ok()?;
    (!rows.is_empty()).then(|| legend_size(&legend_title(name), &rows, h))
}

/// `RD_CORRHATCHLEGEND [corridor] [AT=<x>,<y>|off]`: place the colour key
/// of the corridor's plan hatches with its upper-left corner at AT, move
/// it there when it has one, or remove it (`AT=off`). Without AT the
/// corner is picked, the legend's frame following the cursor. The corridor
/// is the one named, else the one selected in the drawing, else the
/// project's only one; otherwise (or when it already has a legend) a
/// dialog asks first.
pub fn corr_hatch_legend(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (at, target) = parse_args(args)?;
        let corridors: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        if corridors.is_empty() {
            return Err("The project has no corridors; make one with RD_CORRIDOR".into());
        }
        let which = if target.is_empty() {
            super::corridor_hatch::selected_corridor(host, &corridors).or((corridors.len() == 1).then_some(0))
        } else {
            let names: Vec<&str> = corridors.iter().map(String::as_str).collect();
            Some(find_named(&names, &target).ok_or_else(|| format!("No corridor '{target}' (corridors: {})", corridors.join(", ")))?)
        };
        let mut styles = p.corridor_styles();
        let Some(at) = at else {
            // The corner is picked. Straight to the pick when it is clear
            // which corridor and it has no legend yet; else ask first.
            return match which {
                Some(i) if styles.legend_of(&corridors[i]).is_none() => {
                    let (rows, h) = legend_of(&p, &corridors[i])?;
                    if rows.is_empty() {
                        return Err(no_shapes(&corridors[i]));
                    }
                    let size = legend_size(&legend_title(&corridors[i]), &rows, h);
                    host.start_interactive(crate::commands::polished(Box::new(PickLegendCorner { name: corridors[i].clone(), size: Some(size) })));
                    Ok(())
                }
                _ => {
                    let placed = corridors.iter().map(|c| styles.legend_of(c).is_some()).collect();
                    let mut d = LegendDialog::new(corridors.clone(), placed);
                    d.corridor = which.unwrap_or(0);
                    d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
            };
        };
        let Some(i) = which else {
            return Err(format!("Name the corridor: {USAGE} (corridors: {})", corridors.join(", ")));
        };
        let name = corridors[i].clone();
        let tag = Tag::corridor(&name);
        match at {
            Some([n, e]) => {
                let (rows, h) = legend_of(&p, &name)?;
                if rows.is_empty() {
                    return Err(no_shapes(&name));
                }
                let moved = styles.legend_of(&name).is_some();
                styles.set_legend(&name, Some([n, e]));
                p.save_corridor_styles(&styles)?;
                host.push_undo(&undo_cmd("RD_CORRHATCHLEGEND"));
                draw::ensure_layers(host);
                draw::erase_tagged(host, &[LAYER_CORR_LEGD], &tag);
                draw::add_tagged(host, legend_entities(&name, &rows, [n, e], h), &tag);
                host.bump_geometry();
                host.set_dirty();
                let shapes = if rows.len() == 1 { "1 shape".to_owned() } else { format!("{} shapes", rows.len()) };
                host.push_info(&format!(
                    "Civil-OCS: corridor '{name}': {} its plan hatch legend ({shapes}) at N {n:.3} E {e:.3}. It follows the corridor's hatches; the same button moves or removes it.",
                    if moved { "moved" } else { "drew" }
                ));
            }
            None => {
                if styles.legend_of(&name).is_none() {
                    return Err(format!("Corridor '{name}' has no plan hatch legend."));
                }
                styles.set_legend(&name, None);
                p.save_corridor_styles(&styles)?;
                host.push_undo(&undo_cmd("RD_CORRHATCHLEGEND"));
                draw::erase_tagged(host, &[LAYER_CORR_LEGD], &tag);
                host.bump_geometry();
                host.set_dirty();
                host.push_info(&format!("Civil-OCS: corridor '{name}': removed its plan hatch legend."));
            }
        }
        Ok(())
    });
}

/// The corner pick, for a corridor already known: the legend's frame
/// follows the cursor.
struct PickLegendCorner {
    name: String,
    /// The legend's size, when it could be read before the click.
    size: Option<(f64, f64)>,
}

fn corner_prompt(name: &str) -> String {
    format!("RD_CORRHATCHLEGEND  corridor '{name}': pick the upper-left corner of its legend:")
}

fn corner_frame(pt: [f64; 3], size: Option<(f64, f64)>) -> Vec<PreviewWire> {
    crate::station_pick::frame(pt, size.map(|s| s.0), size.map(|s| s.1), true)
}

impl InteractiveCommand for PickLegendCorner {
    fn prompt(&self) -> String {
        corner_prompt(&self.name)
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        corner_frame(pt, self.size)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_CORRHATCHLEGEND {} {}", at_token(pt), self.name))
    }
}

const ACTIONS: [&str; 2] = ["Place or move (click the corner)", "Remove"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Form,
    Pick,
    Done,
}

/// The **Plan Hatch Legend** dialog: the corridor (each says whether it
/// has a legend) and what to do. Place or move takes the corner here,
/// with the frame on the cursor, then dispatches once with `AT=`; Remove
/// dispatches `AT=off`. A refusal reopens it with the reason.
struct LegendDialog {
    corridors: Vec<String>,
    /// Per corridor: it has a legend.
    placed: Vec<bool>,
    /// For the frame's size and the checks (`None` in tests).
    project: Option<Project>,
    corridor: usize,
    action: usize,
    error: Option<String>,
    stage: Stage,
    size: Option<(f64, f64)>,
}

impl LegendDialog {
    fn new(corridors: Vec<String>, placed: Vec<bool>) -> Self {
        Self { corridors, placed, project: None, corridor: 0, action: 0, error: None, stage: Stage::Form, size: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Plan Hatch Legend").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = self.corridors.iter().zip(&self.placed).map(|(c, has)| format!("{c} (legend: {})", if *has { "yes" } else { "no" })).collect();
        d.with_control(DialogControl::InfoText {
            text: "A small colour key of the shapes the corridor's plan hatch shows. It is redrawn with the corridor, so it follows Plan Hatch and the composer's colours.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "corridor".into(), label: "Corridor:".into(), options, default_index: self.corridor })
        .with_control(DialogControl::Choice { id: "action".into(), label: "Legend:".into(), options: ACTIONS.map(String::from).to_vec(), default_index: self.action })
        .submit_label("Apply")
    }

    /// Keep the submitted values; `Ok(true)` when a corner pick follows,
    /// `Ok(false)` to remove, or why neither can be done.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.corridor = choice("corridor", self.corridors.len(), self.corridor);
        self.action = choice("action", ACTIONS.len(), self.action);
        let name = &self.corridors[self.corridor];
        if self.action == 1 {
            let has = match &self.project {
                Some(p) => p.corridor_styles().legend_of(name).is_some(),
                None => self.placed[self.corridor],
            };
            return if has { Ok(false) } else { Err(format!("Corridor '{name}' has no plan hatch legend to remove.")) };
        }
        if let Some(p) = &self.project {
            let (rows, h) = legend_of(p, name)?;
            if rows.is_empty() {
                return Err(no_shapes(name));
            }
            self.size = Some(legend_size(&legend_title(name), &rows, h));
        }
        Ok(true)
    }
}

impl InteractiveCommand for LegendDialog {
    fn prompt(&self) -> String {
        match self.stage {
            Stage::Form => "RD_CORRHATCHLEGEND  Plan hatch legend:".into(),
            Stage::Pick => corner_prompt(&self.corridors[self.corridor]),
            Stage::Done => String::new(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.stage {
            Stage::Pick => {
                self.stage = Stage::Done;
                CommandStep::Dispatch(format!("RD_CORRHATCHLEGEND {} {}", at_token(pt), self.corridors[self.corridor]))
            }
            _ => CommandStep::NeedPoint,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.stage != Stage::Pick {
            return Vec::new();
        }
        corner_frame(pt, self.size)
    }
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            Stage::Form => CommandStep::NeedPoint,
            Stage::Pick => CommandStep::Cancel,
            Stage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == Stage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = Stage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(true) => {
                self.error = None;
                self.stage = Stage::Pick;
                CommandStep::NeedPoint
            }
            Ok(false) => {
                self.stage = Stage::Done;
                CommandStep::Dispatch(format!("RD_CORRHATCHLEGEND AT=off {}", self.corridors[self.corridor]))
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
    use super::super::common::testutil::dispatched;
    use super::*;
    use std::collections::HashMap;

    fn submit(d: &mut LegendDialog, corridor: usize, action: usize) -> CommandStep {
        let choice = |i: usize| DialogValue::Choice { index: i, text: String::new() };
        d.on_dialog_response(DialogResponse::Submitted(HashMap::from([("corridor".to_owned(), choice(corridor)), ("action".to_owned(), choice(action))])))
    }

    #[test]
    fn typed_options() {
        assert_eq!(parse_args("Main Road").unwrap(), (None, "Main Road".into()));
        assert_eq!(parse_args("AT=off Main Road").unwrap(), (Some(None), "Main Road".into()));
        assert_eq!(parse_args("Main Road AT=20,100.5").unwrap(), (Some(Some([100.5, 20.0])), "Main Road".into()), "typed x,y, kept as N/E");
        // A picked point comes back as x:y.
        assert_eq!(parse_args("AT=20:100.5 Main Road").unwrap().0, Some(Some([100.5, 20.0])));
        assert_eq!(parse_args("AT=here X").unwrap_err(), "AT=here: bad point (give it as x,y)");
        assert!(parse_args("SHOW=TOP X").unwrap_err().contains("Unknown option"));
    }

    /// The pick shows the legend's frame hanging from the cursor (the
    /// upper-left corner) and dispatches the typed line once.
    #[test]
    fn the_corner_pick_shows_the_frame_and_dispatches_at() {
        let mut pick = PickLegendCorner { name: "Main Road".into(), size: Some((12.0, 7.0)) };
        assert_eq!(pick.prompt(), "RD_CORRHATCHLEGEND  corridor 'Main Road': pick the upper-left corner of its legend:");
        let wires = pick.on_cursor_move([100.0, 50.0, 0.0]);
        let PreviewWire::Polyline { points, .. } = &wires[0] else { panic!("a frame") };
        assert_eq!(points.as_slice(), [[100.0, 50.0, 0.0], [112.0, 50.0, 0.0], [112.0, 43.0, 0.0], [100.0, 43.0, 0.0], [100.0, 50.0, 0.0]]);
        assert_eq!(dispatched(pick.on_point([100.0, 50.0, 0.0])), "RD_CORRHATCHLEGEND AT=100:50 Main Road");
        // Size unknown: the corner mark alone still follows the cursor.
        let mut pick = PickLegendCorner { name: "X".into(), size: None };
        assert_eq!(pick.on_cursor_move([0.0, 0.0, 0.0]).len(), 1);
    }

    /// The dialog lists each corridor with its legend state; Place takes
    /// the corner itself (no dispatch into a pick); Remove dispatches
    /// `AT=off`, and is refused with the reason when there is none.
    #[test]
    fn the_dialog_picks_the_corner_itself_and_removes_by_dispatch() {
        let mut d = LegendDialog::new(vec!["Main Road".into(), "Ring".into()], vec![true, false]);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Plan Hatch Legend", "Apply"));
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "corridor" => Some(options.clone()),
            _ => None,
        });
        assert_eq!(options.unwrap(), ["Main Road (legend: yes)", "Ring (legend: no)"]);
        // Place on Ring: the dialog closes and the pick is its own.
        assert!(matches!(submit(&mut d, 1, 0), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert_eq!(d.prompt(), "RD_CORRHATCHLEGEND  corridor 'Ring': pick the upper-left corner of its legend:");
        assert_eq!(d.on_cursor_move([1.0, 2.0, 0.0]).len(), 1, "the corner mark follows the cursor");
        assert_eq!(dispatched(d.on_point([5.0, 6.0, 0.0])), "RD_CORRHATCHLEGEND AT=5:6 Ring");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Remove where there is one.
        let mut d = LegendDialog::new(vec!["Main Road".into(), "Ring".into()], vec![true, false]);
        assert_eq!(dispatched(submit(&mut d, 0, 1)), "RD_CORRHATCHLEGEND AT=off Main Road");
        // Remove where there is none: it reopens with the reason, values kept.
        let mut d = LegendDialog::new(vec!["Main Road".into(), "Ring".into()], vec![true, false]);
        assert!(matches!(submit(&mut d, 1, 1), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("still open");
        assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text == "Not applied: Corridor 'Ring' has no plan hatch legend to remove."));
        assert_eq!((d.corridor, d.action), (1, 1));
        // Enter at the pick cancels, Cancel closes.
        let mut d = LegendDialog::new(vec!["A".into()], vec![false]);
        submit(&mut d, 0, 0);
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = LegendDialog::new(vec!["A".into()], vec![false]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }
}
