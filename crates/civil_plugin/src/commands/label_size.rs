// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_LABELSIZE`: the project's one label size control. A factor on every
//! drawn text height (and the tick lengths, gaps and boxes sized from it),
//! saved in `project.json`; a change redraws everything Civil drew in this
//! drawing in one undo group.

use super::*;
use crate::project::LabelScale;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// What a typed `RD_LABELSIZE` asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    List,
    Set(f64),
    Bigger,
    Smaller,
    Reset,
}

fn parse(args: &str) -> Result<Ask, String> {
    let a = args.trim();
    match a.to_ascii_uppercase().as_str() {
        "LIST" => return Ok(Ask::List),
        "+" | "BIGGER" => return Ok(Ask::Bigger),
        "-" | "SMALLER" => return Ok(Ask::Smaller),
        "RESET" | "DEFAULT" => return Ok(Ask::Reset),
        _ => {}
    }
    // `1.5`, `x1.5`, `×1.5` or `150%`.
    let t = a.trim_start_matches(['x', 'X', '×', '*']).trim();
    let (t, percent) = match t.strip_suffix('%') {
        Some(t) => (t.trim(), true),
        None => (t, false),
    };
    let k = t.parse::<f64>().ok().filter(|k| k.is_finite() && *k > 0.0).ok_or_else(|| {
        format!("RD_LABELSIZE {a}: give a factor above 0 (1 is the default, 1.5 half again as big), +, -, RESET or LIST.")
    })?;
    Ok(Ask::Set(if percent { k / 100.0 } else { k }))
}

/// The factor `ask` sets from `old`, within the limits. `None` for `LIST`.
fn wanted(ask: Ask, old: f64) -> Option<f64> {
    let k = match ask {
        Ask::List => return None,
        Ask::Set(k) => k,
        Ask::Bigger => old * LabelScale::STEP,
        Ask::Smaller => old / LabelScale::STEP,
        Ask::Reset => 1.0,
    };
    LabelScale::clamp(k)
}

/// `RD_LABELSIZE [<factor>|+|-|RESET|LIST]`. Bare, with a project open, it
/// opens the Label Size dialog.
pub fn label_size(host: &mut dyn HostApi, args: &str) {
    if args.trim().is_empty() {
        if let Ok(p) = project::current(host) {
            host.start_interactive(crate::commands::polished(Box::new(LabelSizeDialog { scale: p.label_scale(), height: p.label_set().text_height, closed: false })));
            return;
        }
    }
    report(host, |host| {
        let p = project::current(host)?;
        label_size_in(host, &p, args)
    });
}

/// After the project's first alignment (A24): labels taller than a
/// hundredth of its length dwarf the road (1 m text on a 90 m street), so
/// the line names the Label Size button. `None` for a later alignment, or
/// when the labels are in proportion.
pub(super) fn label_size_hint(text_height: f64, length: f64, alignments: usize) -> Option<String> {
    (alignments == 1 && length > 0.0 && text_height > length / 100.0)
        .then(|| format!("  The labels are {} m tall, large for an alignment {:.0} m long. Make them smaller with {}.", fmt(text_height), length, ribbon_path("RD_LABELSIZE").trim_end_matches('\u{2026}')))
}

/// Say [`label_size_hint`] for an alignment `length` long just made in `p`.
pub(super) fn suggest_label_size(host: &mut dyn HostApi, p: &Project, length: f64) {
    if let Some(line) = label_size_hint(p.label_set().text_height, length, p.alignments().len()) {
        host.push_output(&line);
    }
}

/// [`label_size`]'s typed form on a project already found.
pub(super) fn label_size_in(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let ask = if args.trim().is_empty() { Ask::List } else { parse(args)? };
    let old = p.label_scale();
    let Some(new) = wanted(ask, old) else {
        host.push_info(&state_line(p, old));
        return Ok(());
    };
    if new == old {
        let limit = if matches!(ask, Ask::Bigger) && old >= LabelScale::MAX || matches!(ask, Ask::Smaller) && old <= LabelScale::MIN {
            " (its limit)"
        } else {
            ""
        };
        host.push_info(&format!("Civil-OCS: the label size is already ×{}{limit}; nothing redrawn.", fmt(old)));
        return Ok(());
    }
    p.set_label_scale(new)?;
    let note = match ask {
        Ask::Set(k) if (k - new).abs() > 1e-9 => format!(" (limited to {}–{})", LabelScale::MIN, LabelScale::MAX),
        _ => String::new(),
    };
    let done = redraw_all(host, p);
    host.push_info(&format!("{}{note}, was ×{}. {done}", state_line(p, new), fmt(old)));
    Ok(())
}

/// "Civil-OCS: project 'X' label size ×1.25: text 1.25 m".
fn state_line(p: &Project, k: f64) -> String {
    format!("Civil-OCS: project '{}' label size ×{}: drawn text {} m high", p.name, fmt(k), fmt(p.label_set().text_height))
}

/// A factor or height without float noise: up to 4 decimals, no trailing zeros.
fn fmt(x: f64) -> String {
    let s = format!("{:.4}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// What Civil drew in this drawing that a label size change redraws.
#[derive(Debug, Default)]
struct Drawn {
    alignments: Vec<String>,
    views: bool,
    super_views: bool,
    points: bool,
    surfaces: Vec<String>,
    gradings: Vec<String>,
    sections: bool,
    /// Volume tables drawn here with a record in `volumetables.json`.
    tables: bool,
    /// Mass haul views drawn here (`masshauls.json`).
    mass_hauls: bool,
    /// Drawings the project keeps no record of, so they keep their text:
    /// a point table, volume tables drawn before they were recorded, and
    /// quick profiles.
    kept: Vec<String>,
}

impl Drawn {
    fn find(host: &mut dyn HostApi, p: &Project, names: &[String]) -> Self {
        let kinds = |host: &mut dyn HostApi, layers: &[&str], kind: &str| draw::drawn_names(host, layers, kind);
        let mut kept = Vec::new();
        if !kinds(host, &[crate::ptable::LAYER_POINT_TABLE], "PTABLE").is_empty() {
            kept.push(name_the_buttons("the point table (RD_POINTTABLE)"));
        }
        // Volume tables with a record in the project are redrawn; one drawn
        // before the record existed keeps its text (B4).
        let recorded: Vec<String> = p.volume_tables().iter().map(|t| t.key()).collect();
        let vtables = kinds(host, &[crate::sview::LAYER_TABLE], "VTABLE");
        let (tables, unrecorded): (Vec<String>, Vec<String>) = vtables.into_iter().partition(|k| recorded.iter().any(|r| r.eq_ignore_ascii_case(k)));
        if !unrecorded.is_empty() {
            kept.push(name_the_buttons("volume tables drawn before they were recorded (RD_VOLUMETABLE)"));
        }
        if !kinds(host, &[crate::quickprof::LAYER_QUICK_PROFILE], "QPROF").is_empty() {
            kept.push(name_the_buttons("quick profiles (RD_QUICKPROFILE)"));
        }
        Self {
            alignments: draw::drawn_alignments(host),
            views: super::alignment_edit::label_views_drawn(host, p, names),
            super_views: !kinds(host, &crate::superview::SUPER_VIEW_LAYERS, "SUPERVIEW").is_empty(),
            points: super::points::points_drawn(host, p, &[]),
            surfaces: kinds(host, &draw::SURFACE_LAYERS, "SURF"),
            gradings: kinds(host, &draw::GRADING_LAYERS, "GRAD"),
            sections: !kinds(host, &crate::polysect::POLYSECTION_LAYERS, "PSECT").is_empty(),
            tables: !tables.is_empty(),
            mass_hauls: !kinds(host, &crate::masshaul::MASS_LAYERS, crate::masshaul::TAG_KIND).is_empty(),
            kept,
        }
    }

    fn any(&self) -> bool {
        !self.alignments.is_empty() || self.views || self.super_views || self.points || !self.surfaces.is_empty() || !self.gradings.is_empty() || self.sections || self.tables || self.mass_hauls
    }
}

/// Redraw everything Civil drew in this drawing with the project's label
/// sizes as they are now, in one undo group (none when nothing is drawn).
/// Undrawn objects stay undrawn. Returns the summary for the message.
fn redraw_all(host: &mut dyn HostApi, p: &Project) -> String {
    let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    let drawn = Drawn::find(host, p, &names);
    let kept = if drawn.kept.is_empty() { String::new() } else { format!(" Not redrawn (no record in the project; run them again): {}.", drawn.kept.join(", ")) };
    if !drawn.any() {
        return format!("Nothing Civil is drawn here; the next drawing uses it.{kept}");
    }
    host.push_undo(&undo_cmd("RD_LABELSIZE"));
    let mut done: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    // Surfaces and points first: alignment labels are laid out after them.
    let mut n = 0;
    for name in &drawn.surfaces {
        match p.surface(name) {
            Ok(s) => {
                super::surface::draw_surface(host, p, &s);
                n += 1;
            }
            Err(e) => failed.push(format!("surface '{name}' ({e})")),
        }
    }
    count(&mut done, n, "surface");
    if drawn.points {
        match p.points().and_then(|store| super::points::draw_points(host, p, &store, &[]).map(|()| store.points.len())) {
            Ok(k) => done.push(plural(k, "point")),
            Err(e) => failed.push(format!("points ({e})")),
        }
    }
    // Alignments together, so their labels thin against each other.
    let mut list = Vec::new();
    for name in &drawn.alignments {
        match p.alignment(name) {
            Ok(d) => list.push(d),
            Err(e) => failed.push(format!("alignment '{name}' ({e})")),
        }
    }
    let mut n = 0;
    for (name, result) in super::alignment::draw_alignments_with(host, Some(p), &list) {
        match result {
            Ok(()) => n += 1,
            Err(e) => failed.push(format!("alignment '{name}' ({e})")),
        }
    }
    count(&mut done, n, "alignment");
    if drawn.views {
        let (pv, sv) = super::alignment_edit::redraw_label_views(host, p, &names);
        count(&mut done, pv, "profile view");
        count(&mut done, sv, "section view group");
    }
    if drawn.super_views {
        let (k, skipped) = super::super_view::redraw_drawn_super_views(host, p);
        count(&mut done, k, "superelevation view");
        failed.extend(skipped);
    }
    let mut n = 0;
    for name in &drawn.gradings {
        let built = p.grading(name).and_then(|g| super::grading::grade_of(p, &g).map(|(gr, _)| (g, gr)));
        match built {
            Ok((g, gr)) => {
                let tag = Tag::grading(name);
                draw::erase_tagged(host, &draw::GRADING_LAYERS, &tag);
                draw::add_tagged(host, draw::grading_entities(&g.points(), &gr, p.label_set().text_height), &tag);
                n += 1;
            }
            Err(e) => failed.push(format!("grading '{name}' ({e})")),
        }
    }
    count(&mut done, n, "grading");
    if drawn.sections {
        let (k, skipped) = super::polysection::redraw_drawn_sections(host, p);
        count(&mut done, k, "polyline section");
        failed.extend(skipped.into_iter().map(|s| s.trim().to_owned()));
    }
    if drawn.tables {
        let (k, skipped) = super::sections::redraw_volume_tables(host, p, |_| true);
        count(&mut done, k, "volume table");
        failed.extend(skipped);
    }
    if drawn.mass_hauls {
        let (k, skipped) = super::mass_haul::redraw_mass_hauls(host, p, |_| true);
        count(&mut done, k.len(), "mass haul view");
        failed.extend(skipped);
    }
    host.bump_geometry();
    host.set_dirty();
    let failed = if failed.is_empty() { String::new() } else { format!(" Not redrawn: {}.", failed.join("; ")) };
    let done = if done.is_empty() { "Nothing was redrawn.".to_owned() } else { format!("Redrew {}.", done.join(", ")) };
    format!("{done}{failed}{kept}")
}

fn count(done: &mut Vec<String>, n: usize, what: &str) {
    if n > 0 {
        done.push(plural(n, what));
    }
}

/// The bare `RD_LABELSIZE` dialog: the factor, and what to do with it.
/// The host's modal dialogs submit through OK only, so Bigger, Smaller and
/// Reset are an action choice rather than buttons; OK dispatches the typed
/// form, so the dialog and the ribbon buttons share one path.
struct LabelSizeDialog {
    scale: f64,
    height: f64,
    closed: bool,
}

const ACTIONS: [&str; 4] = ["Set the factor below", "Bigger (× 1.25)", "Smaller (÷ 1.25)", "Reset (× 1)"];

impl LabelSizeDialog {
    fn def(&self) -> DialogDef {
        DialogDef::new("Label Size")
            .width(380.0)
            .with_control(DialogControl::InfoText {
                text: format!(
                    "Every drawn label is ×{} now ({} m high text). A change redraws what Civil drew in this drawing, in one undo step.",
                    fmt(self.scale),
                    fmt(self.height)
                ),
                align_h: None,
            })
            .with_control(DialogControl::Choice { id: "action".into(), label: "Action:".into(), options: ACTIONS.iter().map(|s| s.to_string()).collect(), default_index: 0 })
            .with_control(DialogControl::Text { id: "factor".into(), label: format!("Factor ({} to {}):", LabelScale::MIN, LabelScale::MAX), default: fmt(self.scale) })
            .submit_label("Apply")
    }

    /// The typed line a submitted dialog dispatches, or none (Cancel).
    fn line(response: &DialogResponse) -> Option<String> {
        let DialogResponse::Submitted(values) = response else {
            return None;
        };
        let action = match values.get("action") {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => 0,
        };
        let arg = match action {
            1 => "+".to_owned(),
            2 => "-".to_owned(),
            3 => "RESET".to_owned(),
            _ => match values.get("factor") {
                Some(DialogValue::Text(t)) if !t.trim().is_empty() => t.trim().to_owned(),
                _ => return None,
            },
        };
        Some(format!("RD_LABELSIZE {arg}"))
    }
}

impl InteractiveCommand for LabelSizeDialog {
    fn prompt(&self) -> String {
        "RD_LABELSIZE  Label size:".into()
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
        match Self::line(&response) {
            Some(line) => CommandStep::Dispatch(line),
            None => CommandStep::Done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::profiles_hunt::TestHost;
    use crate::project::tests::temp_project;

    /// A24: after the first alignment, labels taller than a hundredth of
    /// its length get the Label Size button named; a later alignment, or
    /// labels in proportion, get nothing.
    #[test]
    fn the_first_alignment_suggests_label_size_when_the_labels_dwarf_it() {
        let hint = label_size_hint(1.0, 91.49, 1).unwrap();
        assert!(hint.contains("1 m tall") && hint.contains("91 m long"), "{hint}");
        assert!(hint.ends_with("Make them smaller with Civil-OCS \u{203a} Project \u{203a} Label Size \u{203a} Label Size.") && !hint.contains("RD_"), "{hint}");
        assert_eq!(label_size_hint(1.0, 100.0, 1), None, "a hundredth is in proportion");
        assert_eq!(label_size_hint(1.0, 2000.0, 1), None);
        assert_eq!(label_size_hint(1.0, 50.0, 2), None, "only after the first alignment");
        assert_eq!(label_size_hint(1.0, 0.0, 1), None);
    }

    #[test]
    fn steps_and_limits() {
        assert_eq!(parse("+"), Ok(Ask::Bigger));
        assert_eq!(parse("-"), Ok(Ask::Smaller));
        assert_eq!(parse("reset"), Ok(Ask::Reset));
        assert_eq!(parse("LIST"), Ok(Ask::List));
        assert_eq!(parse("1.5"), Ok(Ask::Set(1.5)));
        assert_eq!(parse("x2"), Ok(Ask::Set(2.0)));
        assert_eq!(parse("150%"), Ok(Ask::Set(1.5)));
        for bad in ["0", "-2", "abc", "nan", "inf"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(wanted(Ask::Bigger, 1.0), Some(1.25));
        assert_eq!(wanted(Ask::Smaller, 1.0), Some(0.8));
        // Up then down comes back exactly.
        assert_eq!(wanted(Ask::Smaller, wanted(Ask::Bigger, 1.0).unwrap()), Some(1.0));
        assert_eq!(wanted(Ask::Bigger, 9.0), Some(10.0), "clamped at the top");
        assert_eq!(wanted(Ask::Smaller, 0.11), Some(0.1), "clamped at the bottom");
        assert_eq!(wanted(Ask::Set(50.0), 1.0), Some(10.0));
        assert_eq!(wanted(Ask::Set(0.01), 1.0), Some(0.1));
        assert_eq!(wanted(Ask::Reset, 3.0), Some(1.0));
        assert_eq!(wanted(Ask::List, 3.0), None);
    }

    /// The factor is saved in project.json; a project.json without it
    /// reads as 1 and is left byte for byte as it was until a change.
    #[test]
    fn the_factor_is_stored_and_old_files_are_unchanged() {
        let p = temp_project("labelsize-store");
        let path = p.dir.join("project.json");
        let before = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("label_scale"), "a new project writes no factor");
        // An old project.json (no paper height or scale either).
        std::fs::write(&path, "{\"name\": \"P\", \"units\": \"metric\"}").unwrap();
        assert_eq!(p.label_scale(), 1.0);
        assert_eq!(p.label_set(), p.label_set_unscaled(), "1 changes nothing");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"name\": \"P\", \"units\": \"metric\"}");
        let mut host = TestHost::new();
        label_size_in(&mut host, &p, "+").unwrap();
        assert_eq!(p.label_scale(), 1.25);
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"label_scale\": 1.25"));
        assert_eq!(p.label_set().text_height, 1.25, "1 m × 1.25");
        assert_eq!(p.label_set_unscaled().text_height, 1.0);
        label_size_in(&mut host, &p, "-").unwrap();
        assert_eq!(p.label_scale(), 1.0);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("label_scale"), "back at 1: not written");
        // Out of range: clamped; a damaged value reads as its nearest limit.
        label_size_in(&mut host, &p, "40").unwrap();
        assert_eq!(p.label_scale(), 10.0);
        assert!(host.infos.last().unwrap().contains("limited to 0.1–10"), "{:?}", host.infos);
        label_size_in(&mut host, &p, "+").unwrap();
        assert!(host.infos.last().unwrap().contains("already ×10 (its limit)"), "{:?}", host.infos);
        label_size_in(&mut host, &p, "RESET").unwrap();
        assert_eq!(p.label_scale(), 1.0);
        assert!(label_size_in(&mut host, &p, "0").is_err());
        assert!(host.undo.is_empty(), "nothing drawn: no undo group");
    }

    /// Explicit TEXT= on the label set and on an alignment's own set are
    /// multiplied too, and the ticks with them.
    #[test]
    fn explicit_heights_and_ticks_scale() {
        let p = temp_project("labelsize-explicit");
        p.save_label_set(&draw::LabelSet { text_height: 3.0, text_height_set: true, ..Default::default() }).unwrap();
        p.save_label_overrides("A", &draw::LabelOverrides { text_height: Some(5.0), ..Default::default() }).unwrap();
        p.set_label_scale(2.0).unwrap();
        let (set, own) = (p.label_set(), p.label_set_for("A"));
        assert_eq!((set.text_height, set.major_tick, set.minor_tick, set.label_scale), (6.0, 8.0, 4.0, 2.0));
        assert_eq!((own.text_height, own.label_scale), (10.0, 2.0));
        assert_eq!(p.label_set_for_unscaled("A").text_height, 5.0, "the settings show what was typed");
        assert_eq!(set.label_height(0.5), 1.0);
    }

    /// A point style's LABELSIZE= is multiplied; the marker keeps its size.
    #[test]
    fn point_labels_scale_and_markers_do_not() {
        use civil_engine::points::{CogoPoint, PointStyle};
        let pt = CogoPoint { number: 1, name: None, northing: 0.0, easting: 0.0, elevation: Some(1.0), desc: "X".into(), layer: None };
        let style = PointStyle { size: Some(2.0), label_size: Some(0.6), ..Default::default() };
        let heights = |k: f64, s: Option<&PointStyle>| -> (Vec<f64>, usize) {
            let es = draw::cogo_point(&pt, 1.0, k, &[], s);
            let hs = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.height) } else { None }).collect();
            let lines = es.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
            (hs, lines)
        };
        assert!(heights(2.0, Some(&style)).0.iter().all(|h| (h - 1.2).abs() < 1e-12));
        assert!(heights(2.0, None).0.iter().all(|h| (h - 2.0 * civil_engine::points::DEFAULT_LABEL_SIZE).abs() < 1e-12));
        let marker = |k| draw::cogo_point(&pt, 1.0, k, &[], Some(&style)).into_iter().filter(|e| !matches!(e, EntityType::Text(_))).collect::<Vec<_>>();
        assert_eq!(format!("{:?}", marker(1.0)), format!("{:?}", marker(2.0)), "the marker is the same");
    }

    /// A profile view's own TEXT= (RD_PROFVIEWSTYLE) is multiplied too.
    #[test]
    fn a_view_styles_own_text_scales() {
        use civil_engine::alignment::build::{from_pis, Pi};
        let p = temp_project("labelsize-view");
        let pis = [Pi::new(civil_engine::Point::new(0.0, 0.0), None), Pi::new(civil_engine::Point::new(200.0, 0.0), None)];
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let fg = civil_engine::profile::ProfileData {
            name: "FG".into(),
            alignment: "A".into(),
            source: civil_engine::profile::Source::Layout,
            pvis: vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(200.0, 3.0)],
            ..Default::default()
        };
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        v.text_height = Some(2.0);
        let heights = |set: &draw::LabelSet| -> Vec<f64> {
            super::super::profile::profile_view_entities(&p, &v, &a, std::slice::from_ref(&fg), set)
                .iter()
                .filter_map(|e| if let EntityType::Text(t) = e { Some(t.height) } else { None })
                .collect()
        };
        let one = heights(&p.label_set());
        let two = heights(&p.label_set().scaled(2.0));
        assert!(one.contains(&2.0) && !one.is_empty());
        assert_eq!(two, one.iter().map(|h| h * 2.0).collect::<Vec<_>>(), "every view text × 2");
    }

    #[test]
    fn dialog_dispatches_the_typed_form() {
        let d = LabelSizeDialog { scale: 1.25, height: 1.25, closed: false };
        let def = d.def();
        assert_eq!(def.title, "Label Size");
        let submit = |action: usize, factor: &str| {
            let v = [
                ("action".to_string(), DialogValue::Choice { index: action, text: String::new() }),
                ("factor".to_string(), DialogValue::Text(factor.into())),
            ];
            LabelSizeDialog::line(&DialogResponse::Submitted(v.into_iter().collect()))
        };
        assert_eq!(submit(0, " 1.5 "), Some("RD_LABELSIZE 1.5".into()));
        assert_eq!(submit(0, ""), None);
        assert_eq!(submit(1, "9"), Some("RD_LABELSIZE +".into()));
        assert_eq!(submit(2, "9"), Some("RD_LABELSIZE -".into()));
        assert_eq!(submit(3, "9"), Some("RD_LABELSIZE RESET".into()));
        assert_eq!(LabelSizeDialog::line(&DialogResponse::Cancelled), None);
        let mut d = d;
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none(), "answered: it stays shut");
    }
}
