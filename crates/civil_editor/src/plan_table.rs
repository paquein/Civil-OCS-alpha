// SPDX-License-Identifier: GPL-3.0-only
//! The live plan table: the element table (Radius and spiral Length typed
//! cells) and the PI table (N, E, Radius, spiral in and out), with an
//! Elements/PIs switch. Cells are copies of the session's values; a typed
//! value that the engine refuses is shown and the cell falls back to the
//! session's value on the next frame, since nothing else holds the typed one.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::Alignment;
use civil_engine::edit_session::EditSession;
use civil_engine::format::format_station;
use civil_engine::view::{ElementKind, ElementRow};
use civil_engine::Point;
use eframe::egui::{self, vec2, Align, RichText};

use crate::control::{self, Named as _};
use crate::theme;

/// Which table the panel shows. The PI table is the plan's default, as the
/// window layout draws it; the element grid stays a click away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableView {
    Elements,
    #[default]
    Pis,
}

/// What an element is to its PI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    SpiralIn,
    Curve,
    SpiralOut,
    /// An element of a PI with two curves: shown, not typed (RD_ALIGNEDIT).
    Locked,
}

/// Hover text on the cells of a two-curve PI.
pub const LOCKED_HINT: &str = "This PI has two curves; use RD_ALIGNEDIT to change them";

/// A value typed into a cell, to apply to the session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlanEdit {
    Radius(usize, f64),
    /// PI index, `true` for the entry spiral, new length.
    Spiral(usize, bool, f64),
    Move(usize, Point),
}

/// What a frame of the table did.
#[derive(Debug, Default)]
pub struct Output {
    pub edits: Vec<PlanEdit>,
    pub clicked_element: Option<usize>,
    pub clicked_pi: Option<usize>,
}

/// For each element, the PI it belongs to and its part in that PI's curve,
/// or `None` for a tangent. `None` overall when the elements don't match
/// what the PIs would build, so the cells stay read-only.
pub fn element_roles(pis: &[Pi], kinds: &[ElementKind]) -> Option<Vec<Option<(usize, Role)>>> {
    let mut roles = vec![None; kinds.len()];
    let mut at = 0;
    let take = |roles: &mut Vec<Option<(usize, Role)>>, at: &mut usize, pi: usize, si: f64, so: f64, locked: bool| -> bool {
        while kinds.get(*at) == Some(&ElementKind::Line) {
            *at += 1;
        }
        let want: Vec<(ElementKind, Role)> = [
            (si > 0.0).then_some((ElementKind::Spiral, Role::SpiralIn)),
            Some((ElementKind::Curve, Role::Curve)),
            (so > 0.0).then_some((ElementKind::Spiral, Role::SpiralOut)),
        ]
        .into_iter()
        .flatten()
        .collect();
        for (kind, role) in want {
            if kinds.get(*at) != Some(&kind) {
                return false;
            }
            roles[*at] = Some((pi, if locked { Role::Locked } else { role }));
            *at += 1;
        }
        true
    };
    for (i, pi) in pis.iter().enumerate() {
        if i == 0 || i + 1 == pis.len() {
            continue;
        }
        if pi.radius.is_some() && !take(&mut roles, &mut at, i, pi.spiral_in, pi.spiral_out, pi.radius2.is_some()) {
            return None;
        }
        if pi.radius2.is_some() && !take(&mut roles, &mut at, i, pi.spiral_in2, pi.spiral_out2, true) {
            return None;
        }
    }
    while kinds.get(at) == Some(&ElementKind::Line) {
        at += 1;
    }
    (at == kinds.len()).then_some(roles)
}

/// Apply one typed value as a single session edit.
pub fn apply(session: &mut EditSession, edit: PlanEdit) -> Result<(), String> {
    let pis = session.pis().to_vec();
    let check = |i: usize| -> Result<&Pi, String> { pis.get(i).ok_or_else(|| format!("There is no PI {}", i + 1)) };
    match edit {
        PlanEdit::Move(i, to) => {
            if !to.n.is_finite() || !to.e.is_finite() {
                return Err("Northing and easting must be numbers".into());
            }
            check(i)?;
            session.move_pi(i, to)
        }
        PlanEdit::Radius(i, radius) => {
            check(i)?;
            if i == 0 || i + 1 == pis.len() {
                return Err("The first and last PIs are the alignment's ends; they can't have a curve".into());
            }
            session.set_radius(i, Some(radius))
        }
        PlanEdit::Spiral(i, entry, length) => {
            let pi = check(i)?;
            if pi.radius.is_none() && length > 0.0 {
                return Err(format!("PI {} has no curve, so it can't take a spiral; give it a radius first", i + 1));
            }
            let (si, so) = if entry { (length, pi.spiral_out) } else { (pi.spiral_in, length) };
            session.set_spiral(i, si, so)
        }
    }
}

/// Whether a cell's widget finished an edit this frame.
///
/// egui re-parses the cell's rounded text when focus is lost, so a cell that was
/// only clicked comes back rounded. A value within half a unit of the last
/// displayed decimal of the model is that rounding, not an edit.
fn committed(response: &egui::Response, value: f64, model: f64, decimals: i32) -> bool {
    differs(value, model, decimals) && !response.dragged() && (response.changed() || response.drag_stopped() || response.lost_focus())
}

/// Whether `value` differs from `model` as displayed with `decimals` decimals.
pub fn differs(value: f64, model: f64, decimals: i32) -> bool {
    (value - model).abs() > 0.5 * 10f64.powi(-decimals)
}

fn drag(value: &mut f64, decimals: usize) -> egui::DragValue<'_> {
    egui::DragValue::new(value).speed(0.0).min_decimals(decimals).max_decimals(decimals + 2).update_while_editing(false)
}

const HEAD: f32 = 12.0;

/// A fixed-width cell with its content on the left, so headings and rows
/// line up whatever each widget's own size is.
fn cell<R>(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(w, 20.0), egui::Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(w);
        add(ui)
    })
    .inner
}

/// Reserve the heading row above the rows; [`paint_heading`] fills it once
/// the body has scrolled.
///
/// The headings used to be a plain row of labels, which draws as wide as its
/// columns and is not clipped: in Both mode at a narrow window the plan
/// table's last heading ran under the PVI table beside it. Like the PVI
/// table, the headings are now painted inside a strip of this table's own
/// width and follow the body's horizontal scroll, so they never cross into
/// the neighbouring column.
fn heading_strip(ui: &mut egui::Ui) -> egui::Rect {
    ui.allocate_response(vec2(ui.available_width(), 20.0), egui::Sense::hover()).rect
}

/// The headings, offset by the body's horizontal scroll and clipped to the
/// strip [`heading_strip`] reserved. The cells' fixed widths and 4 px spacing
/// give each heading the same left as its column.
fn paint_heading(ui: &egui::Ui, strip: egui::Rect, cols: &[(&str, f32)], offset: f32) {
    let painter = ui.painter().with_clip_rect(strip);
    // A header band in the stripe colour, as every table's heading row.
    painter.rect_filled(strip, theme::radius::SM, theme::STRIPE);
    let mut x = strip.left() - offset;
    for (name, w) in cols {
        painter.text(
            egui::pos2(x, strip.center().y),
            egui::Align2::LEFT_CENTER,
            *name,
            egui::FontId::monospace(HEAD),
            theme::TEXT_DIM,
        );
        x += *w + 4.0;
    }
}

fn text(s: String) -> RichText {
    RichText::new(s).size(HEAD).monospace()
}

/// A plain value that still takes the row click.
fn plain(ui: &mut egui::Ui, w: f32, s: String, clicked: &mut bool) {
    let r = cell(ui, w, |ui| ui.add(egui::Label::new(text(s)).sense(egui::Sense::click())));
    *clicked |= r.clicked();
}

/// A plain value; on a two-curve PI's element, its hover says why.
fn plain_h(ui: &mut egui::Ui, w: f32, s: String, clicked: &mut bool, role: Option<(usize, Role)>) {
    let r = cell(ui, w, |ui| ui.add(egui::Label::new(text(s)).sense(egui::Sense::click())));
    *clicked |= r.clicked();
    if matches!(role, Some((_, Role::Locked))) {
        r.on_hover_text(LOCKED_HINT);
    }
}

/// The element table. `roles` is `None` when the cells are read-only.
pub fn elements(
    ui: &mut egui::Ui,
    rows: &[ElementRow],
    roles: Option<&[Option<(usize, Role)>]>,
    selected: Option<usize>,
    scroll_to: &mut bool,
) -> Output {
    let cols = [("#", 46.0), ("Type", 60.0), ("Start", 84.0), ("End", 84.0), ("Length", 76.0), ("Radius", 80.0), ("A", 62.0), ("Δ°", 62.0)];
    control::table("Element table", &["#", "Type", "Start", "End", "Length", "Radius", "A", "Delta (deg)"], || {
        rows.iter()
            .map(|row| {
                vec![
                    (row.index + 1).to_string(),
                    row.kind.type_name().to_owned(),
                    format_station(row.sta_start, 2),
                    format_station(row.sta_end, 2),
                    format!("{:.2}", row.length),
                    row.radius.map_or("-".into(), |v| format!("{v:.2}")),
                    row.spiral_a.map_or("-".into(), |v| format!("{v:.3}")),
                    row.delta.map_or("-".into(), |v| format!("{:.2}", v.to_degrees())),
                ]
            })
            .collect()
    });
    let strip = heading_strip(ui);
    let mut out = Output::default();
    let scroll = egui::ScrollArea::both().id_salt("element-table").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 1.0);
        for row in rows {
            let role = roles.and_then(|r| r.get(row.index).copied().flatten());
            let mut clicked = false;
            ui.horizontal(|ui| {
                let is = selected == Some(row.index);
                let r = cell(ui, cols[0].1, |ui| ui.add(egui::Button::selectable(is, text(format!("{:>3}", row.index + 1)))));
                let r = r.named(&format!("Element row {}", row.index + 1));
                clicked |= r.clicked();
                if is && *scroll_to {
                    r.scroll_to_me(Some(Align::Center));
                }
                plain(ui, cols[1].1, row.kind.type_name().to_owned(), &mut clicked);
                plain(ui, cols[2].1, format_station(row.sta_start, 2), &mut clicked);
                plain(ui, cols[3].1, format_station(row.sta_end, 2), &mut clicked);
                // Length: a spiral's is a typed cell.
                match role {
                    Some((pi, r @ (Role::SpiralIn | Role::SpiralOut))) => {
                        let model = row.length;
                        let mut v = model;
                        let resp = cell(ui, cols[4].1, |ui| ui.add(drag(&mut v, 2)));
                        clicked |= resp.clicked();
                        if committed(&resp, v, model, 2) {
                            out.edits.push(PlanEdit::Spiral(pi, r == Role::SpiralIn, v));
                        }
                    }
                    _ => plain_h(ui, cols[4].1, format!("{:.2}", row.length), &mut clicked, role),
                }
                // Radius: a curve's is a typed cell.
                match (role, row.radius) {
                    (Some((pi, Role::Curve)), Some(model)) => {
                        let mut v = model;
                        let resp = cell(ui, cols[5].1, |ui| ui.add(drag(&mut v, 2)));
                        clicked |= resp.clicked();
                        if committed(&resp, v, model, 2) {
                            out.edits.push(PlanEdit::Radius(pi, v));
                        }
                    }
                    (_, radius) => plain_h(ui, cols[5].1, radius.map_or("-".into(), |v| format!("{v:.2}")), &mut clicked, role),
                }
                plain(ui, cols[6].1, row.spiral_a.map_or("-".into(), |v| format!("{v:.3}")), &mut clicked);
                plain(ui, cols[7].1, row.delta.map_or("-".into(), |v| format!("{:.2}°", v.to_degrees())), &mut clicked);
            });
            if clicked {
                out.clicked_element = Some(row.index);
            }
        }
        *scroll_to = false;
    });
    paint_heading(ui, strip, &cols, scroll.state.offset.x);
    out
}

/// The smallest factor [`pi_columns`] scales to; below it the table scrolls
/// sideways rather than shrink its values unreadably.
const PI_MIN_SCALE: f32 = 0.85;

/// The PI table's column widths when the table is `avail` points wide.
///
/// Both mode gives the plan's and the profile's tables half the window each.
/// At 1600x900 the PI table's natural width is wider than its half, and the
/// Length column used to be cut off at that edge; the columns are scaled down
/// together there so every one stays whole. Below [`PI_MIN_SCALE`] they keep a
/// readable size and the table scrolls sideways inside its own half, like the
/// element table. Plan alone is wide enough and keeps the natural widths.
fn pi_columns(avail: f32) -> [(&'static str, f32); 8] {
    const NATURAL: [(&str, f32); 8] = [
        ("#", 46.0),
        ("Station", 84.0),
        ("Northing", 110.0),
        ("Easting", 110.0),
        ("Radius", 84.0),
        ("Spiral in", 84.0),
        ("Spiral out", 84.0),
        ("Length", 76.0),
    ];
    // The rows' cell spacing (see `pi_table`).
    const CELL_SPACING: f32 = 4.0;
    // Room the floating scroll bar overlays at the right edge when it shows.
    const BAR: f32 = 6.0;
    let gaps = CELL_SPACING * (NATURAL.len() - 1) as f32;
    let cells: f32 = NATURAL.iter().map(|(_, w)| *w).sum();
    let room = (avail - BAR - gaps).max(1.0);
    let scale = (room / cells).clamp(PI_MIN_SCALE, 1.0);
    NATURAL.map(|(name, w)| (name, (w * scale).floor()))
}

/// The PI table: Station and Length are read for reference; N and E move the
/// PI; Radius, Spiral in and Spiral out edit its curve. The alignment's two
/// ends have a position only. `stations` and `lengths` are parallel to `pis`
/// (see [`pi_table_extra`]); a missing one shows `-`.
pub fn pi_table(
    ui: &mut egui::Ui,
    pis: &[Pi],
    selected: Option<usize>,
    stations: &[Option<f64>],
    lengths: &[Option<f64>],
) -> Output {
    let cols = pi_columns(ui.available_width());
    control::table("PI table", &["#", "Station", "Northing", "Easting", "Radius", "Spiral in", "Spiral out", "Length"], || {
        let dash = || "-".to_owned();
        pis.iter()
            .enumerate()
            .map(|(i, pi)| {
                let interior = i != 0 && i + 1 != pis.len();
                vec![
                    (i + 1).to_string(),
                    stations.get(i).copied().flatten().map_or_else(dash, |s| format_station(s, 2)),
                    format!("{:.3}", pi.point.n),
                    format!("{:.3}", pi.point.e),
                    if interior { format!("{:.2}", pi.radius.unwrap_or(0.0)) } else { dash() },
                    if interior { format!("{:.2}", pi.spiral_in) } else { dash() },
                    if interior { format!("{:.2}", pi.spiral_out) } else { dash() },
                    if interior { curve_length(lengths, i) } else { dash() },
                ]
            })
            .collect()
    });
    let strip = heading_strip(ui);
    let mut out = Output::default();
    let scroll = egui::ScrollArea::both().id_salt("pi-table").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 1.0);
        for (i, pi) in pis.iter().enumerate() {
            let interior = i != 0 && i + 1 != pis.len();
            let mut clicked = false;
            ui.horizontal(|ui| {
                let r = cell(ui, cols[0].1, |ui| ui.add(egui::Button::selectable(selected == Some(i), text(format!("{:>3}", i + 1)))));
                let r = r.named(&format!("PI row {}", i + 1));
                clicked |= r.clicked();
                let station = stations.get(i).copied().flatten().map_or("-".into(), |s| format_station(s, 2));
                plain(ui, cols[1].1, station, &mut clicked);
                let (mut n, mut e) = (pi.point.n, pi.point.e);
                let resp = cell(ui, cols[2].1, |ui| ui.add(drag(&mut n, 3)));
                clicked |= resp.clicked();
                let moved_n = committed(&resp, n, pi.point.n, 3);
                let resp = cell(ui, cols[3].1, |ui| ui.add(drag(&mut e, 3)));
                clicked |= resp.clicked();
                if moved_n || committed(&resp, e, pi.point.e, 3) {
                    out.edits.push(PlanEdit::Move(i, Point::new(n, e)));
                }
                if !interior {
                    for c in &cols[4..] {
                        plain(ui, c.1, "-".into(), &mut clicked);
                    }
                    return;
                }
                if pi.radius2.is_some() {
                    let show = |v: String| text(v);
                    for (k, v) in [(4, pi.radius.unwrap_or(0.0)), (5, pi.spiral_in), (6, pi.spiral_out)] {
                        let r = cell(ui, cols[k].1, |ui| ui.add(egui::Label::new(show(format!("{v:.2}"))).sense(egui::Sense::click())));
                        clicked |= r.clicked();
                        r.on_hover_text(LOCKED_HINT);
                    }
                    plain(ui, cols[7].1, curve_length(lengths, i), &mut clicked);
                    return;
                }
                let mut v = pi.radius.unwrap_or(0.0);
                let resp = cell(ui, cols[4].1, |ui| ui.add(drag(&mut v, 2)));
                clicked |= resp.clicked();
                if committed(&resp, v, pi.radius.unwrap_or(0.0), 2) {
                    out.edits.push(PlanEdit::Radius(i, v));
                }
                for (k, entry) in [(5, true), (6, false)] {
                    let model = if entry { pi.spiral_in } else { pi.spiral_out };
                    let mut v = model;
                    let resp = cell(ui, cols[k].1, |ui| ui.add(drag(&mut v, 2)));
                    clicked |= resp.clicked();
                    if committed(&resp, v, model, 2) {
                        out.edits.push(PlanEdit::Spiral(i, entry, v));
                    }
                }
                plain(ui, cols[7].1, curve_length(lengths, i), &mut clicked);
            });
            if clicked {
                out.clicked_pi = Some(i);
            }
        }
    });
    paint_heading(ui, strip, &cols, scroll.state.offset.x);
    out
}

/// The Station and curve Length columns for [`pi_table`], parallel to `pis`.
/// The station is the saved alignment's displayed PI station; the length is
/// the total of that PI's curves (both when it holds two). A PI the data
/// can't place has `None`, shown as `-`.
pub fn pi_table_extra(a: &Alignment, pis: &[Pi], rows: &[ElementRow]) -> (Vec<Option<f64>>, Vec<Option<f64>>) {
    let stations = match build::to_pis_with_stations(a) {
        Ok(list) if list.len() == pis.len() => list.into_iter().map(|(_, station)| Some(station)).collect(),
        _ => vec![None; pis.len()],
    };
    let kinds: Vec<ElementKind> = rows.iter().map(|row| row.kind).collect();
    let mut lengths: Vec<Option<f64>> = vec![None; pis.len()];
    if let Some(roles) = element_roles(pis, &kinds) {
        for (row, role) in rows.iter().zip(roles) {
            let Some((pi, _)) = role else { continue };
            if row.kind != ElementKind::Curve {
                continue;
            }
            if let Some(slot) = lengths.get_mut(pi) {
                *slot = Some(slot.unwrap_or(0.0) + row.length);
            }
        }
    }
    (stations, lengths)
}

fn curve_length(lengths: &[Option<f64>], i: usize) -> String {
    lengths.get(i).copied().flatten().map_or("-".into(), |v| format!("{v:.2}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_extra_gives_each_pis_station_and_curve_length() {
        // A right-angle turn at (100, 0) with R 30: the PI's station is the
        // tangent point's station plus the tangent length (70 + 30), and its
        // curve is a quarter circle of 30 m radius (47.1239 m).
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(100.0, 0.0), Some(30.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        let data = civil_engine::alignment::AlignmentData {
            name: Some("A".into()),
            coord_geom: build::from_pis(&pis).unwrap(),
            ..Default::default()
        };
        let a = Alignment::new(&data).unwrap();
        let rows = civil_engine::view::element_rows(&a);
        let session_pis = build::to_pis(&a).unwrap();
        let (stations, lengths) = pi_table_extra(&a, &session_pis, &rows);
        assert_eq!(stations.len(), session_pis.len());
        assert!((stations[0].unwrap() - 0.0).abs() < 1e-9);
        assert!((stations[1].unwrap() - 100.0).abs() < 1e-9, "{stations:?}");
        assert!((lengths[1].unwrap() - 30.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{lengths:?}");
        assert!(lengths[0].is_none() && lengths[2].is_none(), "the ends have no curve");
    }

    #[test]
    fn a_clicked_cell_reparsed_rounded_is_not_an_edit() {
        // N 12.34567 shown with 3 decimals comes back 12.346.
        assert!(!differs(12.346, 12.34567, 3));
        assert!(differs(12.4, 12.34567, 3));
        assert!(!differs(20.0, 20.004, 2));
        assert!(differs(21.0, 20.0, 2));
    }

    #[test]
    fn headings_are_clipped_to_their_table_and_follow_its_scroll() {
        // The strip is only 100 px wide inside a 400 px screen, as in Both
        // mode where the plan table shares the bottom panel. The second
        // heading starts at 46 + 4 = 50 and would run past the strip; its
        // paint must be clipped there, not at the screen or the neighbour.
        let ctx = egui::Context::default();
        let strip = egui::Rect::from_min_size(egui::pos2(10.0, 5.0), egui::vec2(100.0, 20.0));
        let cols = [("#", 46.0), ("Δ°", 62.0)];
        let shapes_for = |offset: f32| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 40.0))),
                    ..Default::default()
                },
                |ui| paint_heading(ui, strip, &cols, offset),
            );
            let shapes = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos.x, s.clip_rect.right())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.textures_delta.clear();
            shapes
        };
        let shapes = shapes_for(0.0);
        assert_eq!(shapes.len(), 2, "{shapes:?}");
        assert_eq!(shapes[1].1, strip.left() + 50.0);
        for (text, _, clip_right) in &shapes {
            assert!(*clip_right <= strip.right() + 0.01, "{text} paints past its table: {clip_right} > {}", strip.right());
        }
        // Scrolled sideways, the headings move with the columns.
        let shapes = shapes_for(20.0);
        assert_eq!(shapes[1].1, strip.left() + 30.0);
    }

    #[test]
    fn a_two_curve_pis_elements_are_locked() {
        let p = |n: f64| Pi::new(Point::new(n, 0.0), None);
        let mut mid = Pi::new(Point::new(10.0, 10.0), Some(50.0));
        mid.radius2 = Some(80.0);
        let pis = [p(0.0), mid, p(20.0)];
        let kinds = [ElementKind::Line, ElementKind::Curve, ElementKind::Curve, ElementKind::Line];
        let roles = element_roles(&pis, &kinds).expect("roles");
        assert_eq!(roles, vec![None, Some((1, Role::Locked)), Some((1, Role::Locked)), None]);
        // A one-curve PI is still typed.
        let mut one = pis;
        one[1].radius2 = None;
        let roles = element_roles(&one, &[ElementKind::Line, ElementKind::Curve, ElementKind::Line]).expect("roles");
        assert_eq!(roles[1], Some((1, Role::Curve)));
    }

    #[test]
    fn a_non_finite_move_is_refused_first() {
        use civil_engine::alignment::{build, AlignmentData};
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(100.0, 50.0), Some(60.0)),
            Pi::new(Point::new(200.0, 0.0), None),
        ];
        let data = AlignmentData { name: Some("T".into()), coord_geom: build::from_pis(&pis).expect("build"), ..Default::default() };
        let mut session = EditSession::open(&data).expect("open");
        for bad in [f64::INFINITY, f64::NAN] {
            let err = apply(&mut session, PlanEdit::Move(1, Point::new(bad, 50.0))).unwrap_err();
            assert_eq!(err, "Northing and easting must be numbers");
            let err = apply(&mut session, PlanEdit::Move(1, Point::new(100.0, bad))).unwrap_err();
            assert_eq!(err, "Northing and easting must be numbers");
        }
    }
}
