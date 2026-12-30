// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_SUPERVIEW`: the superelevation view, lane cross slope against station.

use super::*;
use crate::superview::{self, SuperViewOptions, LAYER_SUPER_GRID, SUPER_VIEW_LAYERS};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The tag the view of `alignment` carries: a rerun for the same alignment
/// erases the old drawing first.
fn tag(alignment: &str) -> Tag {
    Tag::super_view(alignment)
}

/// RD_SUPERVIEW's options (all but `AT=`) for an alignment whose label set
/// has `major` as its major station interval and `text_height`.
fn view_options(opts: &[(String, String)], major: f64, text_height: f64, station_format: crate::draw::StationFormat) -> Result<SuperViewOptions, String> {
    let mut o = SuperViewOptions { hgrid: major, vgrid: SuperViewOptions::DEFAULT_VGRID, vscale: SuperViewOptions::DEFAULT_VSCALE, text_height, station_format };
    for (k, v) in opts {
        let slot = match k.as_str() {
            "HGRID" => &mut o.hgrid,
            "VGRID" => &mut o.vgrid,
            "VSCALE" => &mut o.vscale,
            _ => return Err(format!("Unknown option {k}= (HGRID=, VGRID=, VSCALE=).")),
        };
        *slot = v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a positive number"))?;
    }
    Ok(o)
}

/// Alignments that have superelevation, by name.
fn super_alignments(p: &Project) -> Vec<String> {
    p.alignments().into_iter().filter_map(|d| d.name).filter(|n| p.load_super_file(n).is_some()).collect()
}

/// `RD_SUPERVIEW [alignment] [HGRID=<m>] [VGRID=<%>] [VSCALE=<units per %>]`:
/// draws the left and the right lane's cross slope against station, with
/// axes, station and percent grid, and the start and end station of every
/// curve labelled, on `C-SUPER-*`. The lower-left corner is picked. The rows
/// are the project's own superelevation (balance switch and hand overrides
/// included), so run `RD_SUPERELEV` first. Running it again for the same
/// alignment replaces the drawing; it is one undo step. Bare, it opens a
/// dialog, which takes the corner itself and dispatches the typed form.
pub fn super_view(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (mut opts, hex, rest) = split_args(args);
        let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let names = super_alignments(&p);
            if !names.is_empty() {
                host.start_interactive(crate::commands::polished(Box::new(SuperViewDialog::new(&p, names))));
                return Ok(());
            }
        }
        let alignment = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                // One interactive for both picks, as RD_PROFILEVIEW does.
                let mut args = opts_text(&opts);
                if let Some(at) = &at {
                    args = format!("{args} AT={at}").trim().to_owned();
                }
                PickAlignmentThenPoint::new("RD_SUPERVIEW", args, "Pick the lower-left corner of the superelevation view:", at.is_some()).start(host);
                return Ok(());
            }
        };
        let data = p.alignment(&alignment)?;
        let name = data.name.clone().unwrap_or(alignment);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let set = p.label_set_for(&name);
        let o = view_options(&opts, set.major_station, set.text_height, set.station_format)?;
        o.check(a.length)?;
        let file = p.load_super_file(&name).ok_or_else(|| format!("'{name}' has no superelevation. Run RD_SUPERELEV first."))?;
        let Some(at) = at else {
            host.start_interactive(crate::commands::polished(Box::new(PickCorner { args: format!("{} {name}", opts_text(&opts)).trim().to_owned() })));
            return Ok(());
        };
        let origin = at_xy(&at)?;
        let (curves, warnings) = civil_engine::superelevation::calculate_file(&a, &file);
        o.check_slopes(superview::max_slope(&superview::slope_points(&a, &curves, &file.settings)))?;
        let entities = superview::super_view_entities(&a, &curves, &file.settings, origin, &o);
        let tag = tag(&name);
        host.push_undo(&undo_cmd("RD_SUPERVIEW"));
        draw::ensure_layers(host);
        let erased = draw::erase_tagged(host, &SUPER_VIEW_LAYERS, &tag);
        let n = draw::add_tagged(host, entities, &tag);
        // Where it went, so RD_LABELSIZE can redraw it in place.
        let place = superview::SuperViewPlace { alignment: name.clone(), origin, hgrid: o.hgrid, vgrid: o.vgrid, vscale: o.vscale };
        if let Err(e) = p.save_super_view(&place) {
            host.push_output(&say_the_buttons(&format!("  The view's place could not be saved ({e}); RD_LABELSIZE will not redraw it.")));
        }
        host.bump_geometry();
        host.set_dirty();
        for w in &warnings {
            host.push_output(&format!("  Warning: {w}"));
        }
        host.push_info(&format!(
            "Civil-OCS: Draw Superelevation for '{name}': {}, {n_entities} on {LAYER_SUPER_GRID} and its sister layers{}{}.",
            plural(curves.len(), "curve"),
            if erased > 0 { format!(", replacing the {erased} drawn before") } else { String::new() },
            if file.balance { " (balanced rows)" } else { "" }, n_entities = plural(n, "entity")
        ));
        Ok(())
    });
}

/// Redraw the superelevation views drawn here in place, with the label set
/// as it is now (`RD_LABELSIZE`), inside the caller's undo group. A view
/// with no saved place (drawn before places were saved) or one the project
/// can no longer build keeps its drawing and is named. Returns how many
/// were redrawn and the reasons for the others.
pub(super) fn redraw_drawn_super_views(host: &mut dyn HostApi, p: &Project) -> (usize, Vec<String>) {
    let drawn = draw::drawn_names(host, &SUPER_VIEW_LAYERS, "SUPERVIEW");
    let places = p.super_views();
    let (mut n, mut skipped) = (0, Vec::new());
    for name in drawn {
        let Some(place) = places.iter().find(|v| v.alignment.eq_ignore_ascii_case(&name)) else {
            skipped.push(say_the_buttons(&format!("the superelevation view of '{name}' (drawn before its place was saved; run RD_SUPERVIEW again)")));
            continue;
        };
        let built = (|| {
            let a = Alignment::new(&p.alignment(&name)?).map_err(|e| e.to_string())?;
            let set = p.label_set_for(&name);
            let o = SuperViewOptions { hgrid: place.hgrid, vgrid: place.vgrid, vscale: place.vscale, text_height: set.text_height, station_format: set.station_format };
            o.check(a.length)?;
            let file = p.load_super_file(&name).ok_or_else(|| format!("'{name}' has no superelevation"))?;
            let (curves, _) = civil_engine::superelevation::calculate_file(&a, &file);
            Ok::<_, String>(superview::super_view_entities(&a, &curves, &file.settings, place.origin, &o))
        })();
        match built {
            Ok(entities) => {
                let tag = tag(&name);
                draw::ensure_layers(host);
                draw::erase_tagged(host, &SUPER_VIEW_LAYERS, &tag);
                draw::add_tagged(host, entities, &tag);
                n += 1;
            }
            Err(e) => skipped.push(format!("the superelevation view of '{name}' ({e})")),
        }
    }
    (n, skipped)
}

/// Pick the corner, then dispatch the typed form with `AT=`.
struct PickCorner {
    args: String,
}

impl InteractiveCommand for PickCorner {
    fn prompt(&self) -> String {
        "RD_SUPERVIEW  Pick the lower-left corner of the superelevation view:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, false)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_SUPERVIEW {} {}", at_token(pt), self.args))
    }
}

/// The bare `RD_SUPERVIEW` dialog: the alignment and the grids. OK checks
/// them as the typed form does and takes the corner pick in this same
/// interactive (a Dispatch that opens a second prompt gets cancelled by the
/// host), then dispatches the typed form with `AT=`.
struct SuperViewDialog {
    aligns: Vec<String>,
    /// Per alignment: its label set's major station and text height, its
    /// length, and the largest slope its rows reach (percent).
    info: Vec<(f64, f64, f64, f64)>,
    align: usize,
    /// HGRID, VGRID, VSCALE as typed; blank hgrid is the label set's major
    /// station.
    fields: [String; 3],
    error: Option<String>,
    /// After OK: the options and alignment, waiting for the corner.
    picking: Option<(String, String)>,
    closed: bool,
}

impl SuperViewDialog {
    const FIELDS: [(&'static str, &'static str, &'static str); 3] = [
        ("HGRID", "Station grid (m), blank for the label set's major station:", ""),
        ("VGRID", "Slope grid (%):", "1"),
        ("VSCALE", "Drawing units per % of slope:", "10"),
    ];

    fn new(p: &Project, aligns: Vec<String>) -> Self {
        let info = aligns
            .iter()
            .map(|n| {
                let set = p.label_set_for(n);
                let a = p.alignment(n).ok().and_then(|d| Alignment::new(&d).ok());
                let length = a.as_ref().map_or(0.0, |a| a.length);
                let max = match (&a, p.load_super_file(n)) {
                    (Some(a), Some(file)) => {
                        let (curves, _) = civil_engine::superelevation::calculate_file(a, &file);
                        superview::max_slope(&superview::slope_points(a, &curves, &file.settings))
                    }
                    _ => 0.0,
                };
                (set.major_station, set.text_height, length, max)
            })
            .collect();
        Self { aligns, info, align: 0, fields: Self::FIELDS.map(|f| f.2.to_owned()), error: None, picking: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Draw Superelevation").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d = d
            .with_control(DialogControl::InfoText {
                text: "Draws the left and right lane's cross slope against station from the alignment's superelevation \
                       (RD_SUPERELEV, with its balance switch and hand overrides), on the C-SUPER layers. \
                       Running it again for the same alignment replaces the drawing. OK asks for the lower-left corner."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.aligns.clone(), default_index: self.align });
        for (i, (id, label, _)) in Self::FIELDS.iter().enumerate() {
            d = d.with_control(DialogControl::Text { id: (*id).into(), label: (*label).into(), default: self.fields[i].clone() });
        }
        d.submit_label("Pick Corner")
    }

    /// Keep the submitted values, then the typed options and the alignment,
    /// or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<(String, String), String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        for (i, (id, ..)) in Self::FIELDS.iter().enumerate() {
            match values.get(*id) {
                Some(DialogValue::Text(t)) => self.fields[i] = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => self.fields[i] = x.to_string(),
                _ => {}
            }
        }
        let name = self.aligns[self.align].clone();
        if let Some(e) = rest_name_refusal("alignment", &name) {
            return Err(e);
        }
        let opts: Vec<(String, String)> = Self::FIELDS
            .iter()
            .zip(&self.fields)
            .filter(|(f, v)| !v.is_empty() && **v != f.2)
            .map(|(f, v)| (f.0.to_owned(), v.split_whitespace().collect::<String>()))
            .collect();
        let (major, text_height, length, max) = self.info[self.align];
        // Only checked here; the typed command reads the alignment's set.
        let o = view_options(&opts, major, text_height, Default::default())?;
        o.check(length)?;
        o.check_slopes(max)?;
        Ok((opts_text(&opts), name))
    }
}

impl InteractiveCommand for SuperViewDialog {
    fn prompt(&self) -> String {
        match (&self.picking, &self.error) {
            (Some(_), _) => "RD_SUPERVIEW  Pick the lower-left corner of the superelevation view:".into(),
            (None, Some(e)) => format!("RD_SUPERVIEW  {e}. Fix the values:"),
            (None, None) => "RD_SUPERVIEW  Draw Superelevation:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some((opts, alignment)) => {
                let line = [String::from("RD_SUPERVIEW"), opts, at_token(pt), alignment];
                CommandStep::Dispatch(line.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))
            }
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the corner mark follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.picking.is_none() {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, false)
    }
    /// An Enter at the corner prompt cancels, as at any point prompt; while
    /// the dialog is open it keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.picking.take().is_some() {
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
                self.picking = Some(line);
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
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use std::collections::HashMap;

    fn project_with(name: &str, alignments: &[&str], with_super: &[&str]) -> Project {
        let p = crate::project::tests::temp_project(name);
        for n in alignments {
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 500.0), None)];
            p.save_alignment(&AlignmentData { name: Some((*n).into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        for n in with_super {
            p.save_super(n, &SuperelevationSettings::default()).unwrap();
        }
        p
    }

    fn submit(d: &mut SuperViewDialog, align: usize, hgrid: &str, vgrid: &str, vscale: &str) -> CommandStep {
        let mut v = HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() });
        for (k, x) in [("HGRID", hgrid), ("VGRID", vgrid), ("VSCALE", vscale)] {
            v.insert(k.to_string(), DialogValue::Text(x.to_string()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn options_read_and_refuse() {
        let o = |s: &str| split_args(s).0;
        let d = view_options(&[], 100.0, 2.0, crate::draw::StationFormat::default()).unwrap();
        assert_eq!((d.hgrid, d.vgrid, d.vscale, d.text_height), (100.0, 1.0, 10.0, 2.0));
        let d = view_options(&o("HGRID=50 VGRID=0.5 VSCALE=20"), 100.0, 2.0, crate::draw::StationFormat::default()).unwrap();
        assert_eq!((d.hgrid, d.vgrid, d.vscale), (50.0, 0.5, 20.0));
        for bad in ["HGRID=0", "VGRID=-1", "VSCALE=x", "VSCALE=inf", "FOO=1"] {
            assert!(view_options(&o(bad), 100.0, 2.0, crate::draw::StationFormat::default()).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_alignments_with_superelevation_are_offered() {
        let p = project_with("superview-offer", &["Main", "Ramp"], &["Ramp"]);
        assert_eq!(super_alignments(&p), ["Ramp"]);
    }

    #[test]
    fn the_dialog_owns_the_pick_and_dispatches_once_with_the_corner() {
        let p = project_with("superview-dialog", &["Main", "Ramp"], &["Main", "Ramp"]);
        let mut d = SuperViewDialog::new(&p, vec!["Main".into(), "Ramp".into()]);
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.title, "Draw Superelevation");
        // A bare run offers the three typed options, VSCALE (default 10)
        // among them, so the view's vertical scale can be set from the dialog.
        let text_fields: Vec<(&str, &str)> = def
            .rows
            .iter()
            .flat_map(|r| &r.controls)
            .filter_map(|c| match c {
                DialogControl::Text { id, default, .. } => Some((id.as_str(), default.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(text_fields, [("HGRID", ""), ("VGRID", "1"), ("VSCALE", "10")]);
        // OK does not dispatch: it goes on to the corner in this interactive.
        assert!(matches!(submit(&mut d, 1, "", "0.5", "10"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the host asks again after OK; the dialog stays closed");
        assert!(d.prompt().contains("corner"));
        match d.on_point([12.5, -7.0, 0.0]) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_SUPERVIEW VGRID=0.5 AT=12.5:-7 Ramp"),
            other => panic!("{other:?}"),
        }
        // Enter at the corner prompt cancels.
        let mut d = SuperViewDialog::new(&p, vec!["Main".into()]);
        submit(&mut d, 0, "", "1", "10");
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // Defaults are left out of the line.
        let mut d = SuperViewDialog::new(&p, vec!["Main".into()]);
        submit(&mut d, 0, "", "1", "10");
        match d.on_point([0.0, 0.0, 0.0]) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_SUPERVIEW AT=0:0 Main"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_bad_value_reopens_the_dialog_and_cancel_ends() {
        let p = project_with("superview-bad", &["Main"], &["Main"]);
        let mut d = SuperViewDialog::new(&p, vec!["Main".into()]);
        assert!(matches!(submit(&mut d, 0, "0", "1", "10"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "reopened");
        assert!(d.picking.is_none());
        assert!(d.error.as_deref().unwrap().contains("HGRID"), "{:?}", d.error);
        // A grid too fine for the alignment.
        assert!(matches!(submit(&mut d, 0, "0.01", "1", "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("larger step"), "{:?}", d.error);
        // A slope grid too fine for the rows (the curve reaches several %).
        assert!(matches!(submit(&mut d, 0, "", "0.0001", "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("slope lines"), "{:?}", d.error);
        // Fixed, it goes on.
        assert!(matches!(submit(&mut d, 0, "50", "1", "10"), CommandStep::NeedPoint));
        assert!(d.picking.is_some());
        let mut d = SuperViewDialog::new(&p, vec!["Main".into()]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
