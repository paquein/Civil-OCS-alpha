// SPDX-License-Identifier: GPL-3.0-or-later
//! The mass haul view (`RD_MASSHAUL`, Civil 3D's Mass Haul Diagram): the
//! cumulative mass ordinate of `civil_engine::masshaul` drawn against
//! station as a graph in plan, like the superelevation view. Station runs
//! along x at one drawing unit a metre (internal stations, so a station
//! equation's jump is no distance); volume runs up y at a scale that makes
//! the graph about a third as tall as it is long. The balance line (zero)
//! is drawn heavier, each balance point gets a circle and its station, and
//! each reach's free-haul part (above its free-haul chord) is filled.
//!
//! The view's inputs are saved in the project (`masshauls.json`, one per
//! view name), so the view is recomputed from the volumes and redrawn when
//! its corridor is rebuilt, its alignment or surface changes, or the label
//! size changes.

use civil_engine::alignment::Alignment;
use civil_engine::masshaul::MassHaul;
use ocs_plugin_api::host::codec::entities::{Circle, LwPolyline, TextHorizontalAlignment as H, TextVerticalAlignment as V};
use ocs_plugin_api::host::codec::types::{Color, LineWeight, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

use crate::sview::{line, text};

pub const LAYER_MASS_GRID: &str = "C-MASS-GRID";
pub const LAYER_MASS_TEXT: &str = "C-MASS-TEXT";
pub const LAYER_MASS_LINE: &str = "C-MASS-LINE";
pub const LAYER_MASS_BAL: &str = "C-MASS-BAL";
pub const LAYER_MASS_FREE: &str = "C-MASS-FREE";
pub const MASS_LAYERS: [&str; 5] = [LAYER_MASS_GRID, LAYER_MASS_TEXT, LAYER_MASS_LINE, LAYER_MASS_BAL, LAYER_MASS_FREE];
/// The drawing tag's kind; its name is the view's.
pub const TAG_KIND: &str = "MASSHAUL";

/// A mass haul view's inputs (`masshauls.json`), keyed by its name: what
/// RD_MASSHAUL was given, with the names it resolved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MassHaulView {
    pub name: String,
    pub alignment: String,
    pub group: String,
    pub corridor: String,
    pub surface: String,
    pub swell: f64,
    pub shrink: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freehaul: Option<f64>,
    /// Lower-left corner of the graph.
    pub at: [f64; 2],
}

impl MassHaulView {
    /// Names filled in, finite numbers.
    pub fn drawable(&self) -> bool {
        ![&self.name, &self.alignment, &self.group, &self.corridor, &self.surface].iter().any(|s| s.is_empty())
            && self.at.iter().all(|x| x.is_finite())
            && self.swell.is_finite()
            && self.shrink.is_finite()
    }
}

/// A "nice" grid step (1, 2 or 5 × 10ⁿ) giving about `n` steps over `span`.
pub fn nice_step(span: f64, n: f64) -> f64 {
    let raw = (span / n).max(1e-9);
    let e = 10f64.powf(raw.log10().floor());
    let f = raw / e;
    let k = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    k * e
}

/// A volume as a label: `12 500`, `-3 000`, `0`.
pub fn volume_label(v: f64) -> String {
    let n = v.round() as i64;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// How the view is laid out.
pub struct Layout {
    pub text_height: f64,
    pub station_format: crate::draw::StationFormat,
    /// Station grid spacing, m (the label set's major station).
    pub hgrid: f64,
}

/// Every entity of the view of `m` on alignment `a`, the graph's lower-left
/// corner at `origin`. `title` heads it.
pub fn entities(a: &Alignment, m: &MassHaul, origin: [f64; 2], title: &str, o: &Layout) -> Vec<EntityType> {
    let h = o.text_height;
    let (x0, x1) = (m.rows[0].station, m.rows.last().unwrap().station);
    let len = (x1 - x0).max(1e-6);
    let lo = m.rows.iter().map(|r| r.mass).fold(0.0, f64::min);
    let hi = m.rows.iter().map(|r| r.mass).fold(0.0, f64::max);
    let vstep = nice_step((hi - lo).max(1.0), 6.0);
    let (vmin, vmax) = ((lo / vstep + 1e-9).floor() * vstep, (hi / vstep - 1e-9).ceil() * vstep);
    let (vmin, vmax) = if vmax - vmin < vstep { (vmin, vmin + vstep) } else { (vmin, vmax) };
    // Drawing units per m³: the graph about a third as tall as long, and
    // at least 30 text heights.
    let vscale = (len / 3.0).max(30.0 * h) / (vmax - vmin);
    let to_x = |s: f64| origin[0] + (s - x0);
    let to_y = |v: f64| origin[1] + (v - vmin) * vscale;
    let (left, right, bottom, top) = (to_x(x0), to_x(x1), to_y(vmin), to_y(vmax));
    let mut out = Vec::new();

    // Frame.
    for (p, q) in [((left, bottom), (right, bottom)), ((right, bottom), (right, top)), ((right, top), (left, top)), ((left, top), (left, bottom))] {
        out.push(line(p, q, LAYER_MASS_GRID));
    }
    // Volume grid and labels, both sides.
    let steps = ((vmax - vmin) / vstep).round() as i64;
    for k in 0..=steps {
        let v = vmin + k as f64 * vstep;
        let y = to_y(v);
        if k != 0 && k != steps {
            out.push(line((left, y), (right, y), LAYER_MASS_GRID));
        }
        out.push(text(volume_label(v), (left - h * 0.5, y), h, H::Right, V::Middle, LAYER_MASS_TEXT));
        out.push(text(volume_label(v), (right + h * 0.5, y), h, H::Left, V::Middle, LAYER_MASS_TEXT));
    }
    // The balance line.
    let mut zero = line((left, to_y(0.0)), (right, to_y(0.0)), LAYER_MASS_GRID);
    zero.common_mut().line_weight = LineWeight::Value(35);
    out.push(zero);
    // Station grid at the displayed multiples of the grid step.
    if o.hgrid > 0.0 && len / o.hgrid <= crate::superview::MAX_GRID_LINES {
        let (s_first, s_last) = (a.internal_to_station(x0), a.internal_to_station(x1));
        let mut k = (s_first / o.hgrid - 1e-9).ceil();
        while k * o.hgrid <= s_last + 1e-9 {
            let station = k * o.hgrid;
            k += 1.0;
            let internal = a.station_to_internal(station);
            if internal < x0 - 1e-9 || internal > x1 + 1e-9 || a.in_equation_gap(station) {
                continue;
            }
            let x = to_x(internal);
            if x > left + 1e-9 && x < right - 1e-9 {
                out.push(line((x, bottom), (x, top), LAYER_MASS_GRID));
            }
            out.push(rotated(text(o.station_format.with_decimals(0).format(station), (x, bottom - h), h, H::Right, V::Middle, LAYER_MASS_TEXT)));
        }
    }
    // Free-haul parts, under the curve.
    for r in &m.reaches {
        let Some(f) = &r.free else { continue };
        if f.free_volume <= 0.0 || f.to <= f.from {
            continue;
        }
        let sigma = if r.ahead { 1.0 } else { -1.0 };
        let mut ring = vec![Vector2::new(to_x(f.from), to_y(f.level))];
        for (s, v) in m.curve(f.from, f.to) {
            // Dips back under the chord (a reach with two peaks) are cut.
            let v = if sigma * (v - f.level) < 0.0 { f.level } else { v };
            ring.push(Vector2::new(to_x(s), to_y(v)));
        }
        ring.push(Vector2::new(to_x(f.to), to_y(f.level)));
        out.push(crate::draw::solid_hatch(&ring, Color::from_index(3), LAYER_MASS_FREE));
        out.push(line((to_x(f.from), to_y(f.level)), (to_x(f.to), to_y(f.level)), LAYER_MASS_FREE));
    }
    // The mass curve.
    let mut pl = LwPolyline::new();
    for r in &m.rows {
        pl.add_point(Vector2::new(to_x(r.station), to_y(r.mass)));
    }
    pl.common.layer = LAYER_MASS_LINE.into();
    pl.common.line_weight = LineWeight::Value(50);
    out.push(EntityType::LwPolyline(pl));
    // Balance points: a circle on the line and the station above the frame.
    for &b in &m.balance {
        let (x, y) = (to_x(b), to_y(0.0));
        let mut c = Circle::from_center_radius(Vector3::new(x, y, 0.0), h * 0.6);
        c.common.layer = LAYER_MASS_BAL.into();
        out.push(EntityType::Circle(c));
        out.push(line((x, y), (x, top + h * 0.8), LAYER_MASS_BAL));
        out.push(rotated(text(format!("BP {}", o.station_format.format(a.internal_to_station(b))), (x, top + h), h, H::Left, V::Middle, LAYER_MASS_BAL)));
    }
    // Waste or borrow at the end of the curve.
    if m.end != 0.0 {
        let what = if m.end > 0.0 { "Waste" } else { "Borrow" };
        out.push(text(format!("{what} {} m³", volume_label(m.end.abs())), (right + h * 6.0, to_y(m.end)), h, H::Left, V::Middle, LAYER_MASS_TEXT));
    }
    // Title and totals under the station labels.
    let t = m.totals();
    let ty = bottom - h * 12.0;
    out.push(text(title.to_owned(), (left, ty), h * 1.4, H::Left, V::Middle, LAYER_MASS_TEXT));
    let mut sub = format!("Mass ordinate (m³, cut positive) against station. Hauled {} m³, average {:.0} m", volume_label(t.volume), if t.volume > 0.0 { t.moment / t.volume } else { 0.0 });
    if let Some(fh) = m.freehaul {
        sub.push_str(&format!("; free haul {fh} m: free {} m³, overhaul {} m³·m", volume_label(t.free_volume), volume_label(t.overhaul)));
    }
    out.push(text(sub, (left, ty - h * 2.2), h, H::Left, V::Middle, LAYER_MASS_TEXT));
    out
}

fn rotated(mut e: EntityType) -> EntityType {
    if let EntityType::Text(t) = &mut e {
        t.rotation = std::f64::consts::FRAC_PI_2;
    }
    e
}

/// The station with the alignment's format (internal → displayed).
fn sta(a: &Alignment, s: f64) -> String {
    crate::draw::format_station(a.internal_to_station(s), 2)
}

/// The report as CSV: the station table, then the balance points, the
/// reaches and the totals, each block headed.
pub fn csv(a: &Alignment, m: &MassHaul) -> String {
    // The net of a row is fill − cut like every net volume (user,
    // 2026-12-02). The mass ordinate is not a net: a mass diagram rises in
    // cut, so it stays cut positive and its column says so.
    let mut s = String::from("Station,Cut,Fill,AdjustedCut,AdjustedFill,AdjustedNet (fill positive),MassOrdinate (cut positive)\n");
    for r in &m.rows {
        s.push_str(&format!("{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}\n", sta(a, r.station), r.cut, r.fill, r.adj_cut, r.adj_fill, civil_engine::section::net(r.adj_cut, r.adj_fill), r.mass));
    }
    s.push_str("\nBalancePoint\n");
    for &b in &m.balance {
        s.push_str(&format!("{}\n", sta(a, b)));
    }
    s.push_str("\nReach,From,To,Direction,Closed,Volume,HaulMoment,AverageDistance,FreeVolume,OverhaulVolume,OverhaulDistance,Overhaul\n");
    for (i, r) in m.reaches.iter().enumerate() {
        let (fv, ov, od, oh) = r.free.map_or((String::new(), String::new(), String::new(), String::new()), |f| {
            (format!("{:.3}", f.free_volume), format!("{:.3}", f.over_volume), format!("{:.3}", f.over_distance), format!("{:.3}", f.overhaul))
        });
        s.push_str(&format!(
            "{},{},{},{},{},{:.3},{:.3},{:.3},{fv},{ov},{od},{oh}\n",
            i + 1,
            sta(a, r.from),
            sta(a, r.to),
            if r.ahead { "ahead" } else { "back" },
            if r.closed { "yes" } else { "no" },
            r.volume,
            r.moment,
            r.distance
        ));
    }
    let t = m.totals();
    s.push_str(&format!(
        "\nTotal,Hauled,{:.3},HaulMoment,{:.3},Free,{:.3},OverhaulVolume,{:.3},Overhaul,{:.3},Waste,{:.3},Borrow,{:.3}\n",
        t.volume,
        t.moment,
        t.free_volume,
        t.over_volume,
        t.overhaul,
        m.waste(),
        m.borrow()
    ));
    s
}

/// The short command-line report: balance points, one line per reach,
/// totals and waste or borrow.
pub fn summary_lines(a: &Alignment, m: &MassHaul) -> Vec<String> {
    let mut out = Vec::new();
    let bp: Vec<String> = m.balance.iter().map(|&b| sta(a, b)).collect();
    out.push(format!("  Balance points: {}", if bp.is_empty() { "none".into() } else { bp.join(", ") }));
    for (i, r) in m.reaches.iter().enumerate() {
        let mut l = format!(
            "  Reach {} {} to {}{}: {:.1} m³ hauled {}, average {:.1} m",
            i + 1,
            sta(a, r.from),
            sta(a, r.to),
            if r.closed { "" } else { " (end, to waste/borrow line)" },
            r.volume,
            if r.ahead { "ahead" } else { "back" },
            r.distance
        );
        if let Some(f) = &r.free {
            l.push_str(&format!("; free {:.1} m³, overhaul {:.1} m³ over {:.1} m = {:.1} m³·m", f.free_volume, f.over_volume, f.over_distance, f.overhaul));
        }
        out.push(l);
    }
    let t = m.totals();
    let mut l = format!("  Total hauled {:.1} m³ ({:.1} m³·m)", t.volume, t.moment);
    if m.freehaul.is_some() {
        l.push_str(&format!(", free {:.1} m³, overhaul {:.1} m³·m", t.free_volume, t.overhaul));
    }
    l.push_str(&format!("; waste {:.1} m³, borrow {:.1} m³.", m.waste(), m.borrow()));
    out.push(l);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_labels() {
        assert_eq!(nice_step(1000.0, 6.0), 200.0);
        assert_eq!(nice_step(12.0, 6.0), 2.0);
        assert_eq!(nice_step(70.0, 6.0), 20.0);
        assert_eq!(volume_label(12500.4), "12 500");
        assert_eq!(volume_label(-3000.0), "-3 000");
        assert_eq!(volume_label(0.0), "0");
        assert_eq!(volume_label(999.0), "999");
    }

    fn straight() -> Alignment {
        use civil_engine::alignment::build::{from_pis, Pi};
        use civil_engine::Point;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), None)];
        let data = civil_engine::alignment::AlignmentData { name: Some("A".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        Alignment::new(&data).unwrap()
    }

    /// The triangle of the engine's tests, 50 m free haul: the curve's
    /// apex sits at the top of the grid, one balance point at the end, a
    /// free-haul fill, and every entity on a C-MASS layer.
    #[test]
    fn view_of_a_triangle() {
        let a = straight();
        let m = civil_engine::masshaul::mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.0, Some(50.0)).unwrap();
        let o = Layout { text_height: 2.0, station_format: Default::default(), hgrid: 50.0 };
        let ents = entities(&a, &m, [1000.0, 500.0], "MH", &o);
        assert!(ents.iter().all(|e| MASS_LAYERS.contains(&e.common().layer.as_str())));
        let curve = ents.iter().find_map(|e| match e { EntityType::LwPolyline(p) if p.common.layer == LAYER_MASS_LINE => Some(p), _ => None }).unwrap();
        let ys: Vec<f64> = curve.vertices.iter().map(|v| v.location.y).collect();
        assert_eq!(curve.vertices[0].location.x, 1000.0);
        assert_eq!(curve.vertices[2].location.x, 1200.0);
        // vmin 0, vmax 1000, height max(200/3, 60) → 66.67 units.
        assert!((ys[1] - ys[0] - 200.0 / 3.0).abs() < 1e-9, "{ys:?}");
        assert_eq!(ents.iter().filter(|e| matches!(e, EntityType::Circle(_))).count(), 1);
        assert_eq!(ents.iter().filter(|e| matches!(e, EntityType::Hatch(_))).count(), 1);
        let csv = csv(&a, &m);
        assert!(csv.contains("1,0+000.00,0+200.00,ahead,yes,1000.000,100000.000,100.000,250.000,750.000,125.000,56250.000"), "{csv}");
        let lines = summary_lines(&a, &m);
        assert_eq!(lines[0], "  Balance points: 0+200.00");
    }
}
