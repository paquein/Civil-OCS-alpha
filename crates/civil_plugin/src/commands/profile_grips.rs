// SPDX-License-Identifier: GPL-3.0-or-later
//! Grips on drawn profile views (ux-interaction break 2, choice D3): what
//! you can see in a profile view, you can grab.
//!
//! - a **circle** on every PVI of every design profile the view shows: drag
//!   it anywhere between its neighbours. Settling runs `RD_PVIMOVE`'s typed
//!   line.
//! - a **triangle** on every symmetric parabola, on the curve under (or
//!   over) its PVI, sliding on a vertical axis: pulling it away from the PVI
//!   lengthens the curve, pushing it back shortens it (`L = 8 e / A`, `e`
//!   the curve's offset from the PVI, `A` the grade change). Settling runs
//!   `RD_PVICURVE … L=`. Unsymmetric and circular curves get no triangle:
//!   one offset does not say both of their values.
//! - a **square** at the view's lower-left corner: drag it to move the view
//!   (`RD_MOVE #<handle> FROM= TO=`), with the view's frame as the preview.
//!
//! Declared in the same batch as the alignments' and corridors' grips
//! ([`super::grip_pis`]), re-declared with them, and built like the region
//! grips ([`super::region_grips`]): the declaration keeps a fingerprint of
//! the view and the profile, a drag whose fingerprint no longer matches is
//! refused with the one stale-grip sentence, and the settle dispatches the
//! typed command, so a grip can do nothing the command line cannot.

use std::collections::HashMap;

use civil_engine::profile::{Profile, ProfileData, Pvi, Source, VCurve};
use civil_engine::profile_edit;
use ocs_plugin_api::host::{PluginGrip, PluginGripShape};

use super::*;
use crate::pview::{Frame, ProfileView};
use crate::station_pick::{frame as frame_wires, refused, stroke_text, TICK};

/// Never more profile grips than this (the host caps a plugin at 4096
/// grips in all).
pub(super) const MAX_PROFILE_GRIPS: usize = 1000;
/// The shortest curve a triangle drag gives (m).
const MIN_CURVE: f64 = 1.0;

/// Which grip of a profile view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ProfKind {
    /// PVI `i` of the profile.
    Pvi(usize),
    /// The length of the symmetric parabola at PVI `i`.
    Curve(usize),
    /// The view's lower-left corner: moves the view.
    View,
}

/// What a declared profile grip means.
#[derive(Clone, Debug)]
pub(super) struct ProfDeclared {
    pub view: String,
    /// The design profile; empty for the view's corner.
    pub profile: String,
    pub kind: ProfKind,
    /// A drawn entity of the view (its grid).
    pub anchor: Handle,
    /// The view and the profile when the grip was declared.
    pub fingerprint: u64,
}

/// A profile grip drag in progress.
pub(super) struct ProfDrag {
    pub declared: ProfDeclared,
    view: ProfileView,
    frame: Frame,
    a: Alignment,
    pvis: Vec<Pvi>,
    /// A refusal was told once, not on every coalesced move.
    noted: bool,
}

/// The typed command a settled drag runs.
#[derive(Debug, PartialEq)]
pub(super) enum Settle {
    PviMove(String),
    PviCurve(String),
    Move(String),
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The view as drawn and (for a PVI or curve grip) the profile's PVIs.
fn fingerprint(v: &ProfileView, f: &Frame, pvis: Option<&[Pvi]>) -> u64 {
    fnv(format!("{}\0{:?}\0{}\0{}\0{}\0{}\0{}\0{pvis:?}", v.name.to_lowercase(), v.origin, v.vexag, f.sta0, f.sta1, f.datum, f.top).as_bytes())
}

fn grip_id(view: &str, profile: &str, kind: ProfKind) -> u64 {
    fnv(format!("PROFILE\0{}\0{}\0{kind:?}", view.to_lowercase(), profile.to_lowercase()).as_bytes())
}

/// The grade change at PVI `i` (out minus in, as fractions); `None` at the
/// ends.
fn grade_change(pvis: &[Pvi], i: usize) -> Option<f64> {
    let (p, q, n) = (pvis.get(i.checked_sub(1)?)?, pvis.get(i)?, pvis.get(i + 1)?);
    let g1 = (q.elevation - p.elevation) / (q.station - p.station);
    let g2 = (n.elevation - q.elevation) / (n.station - q.station);
    (g1.is_finite() && g2.is_finite()).then_some(g2 - g1)
}

/// The length a symmetric parabola at PVI `i` takes for the curve to pass
/// through elevation `z` at the PVI's station, or why none does.
fn curve_length(pvis: &[Pvi], i: usize, z: f64) -> Result<f64, String> {
    let a = grade_change(pvis, i).filter(|a| a.abs() > 1e-9).ok_or("the grades either side of the PVI are the same: no curve to size")?;
    let l = 8.0 * (z - pvis[i].elevation) / a;
    if l < MIN_CURVE {
        return Err(format!("the curve lies on the other side of the PVI (a curve is at least {MIN_CURVE} m long)"));
    }
    Ok((l * 100.0).round() / 100.0)
}

/// The design profiles `v` shows, with their PVIs inside the view.
fn shown_designs(v: &ProfileView, profiles: &[ProfileData]) -> Vec<ProfileData> {
    v.shown(profiles).iter().filter(|pr| pr.source == Source::Layout && pr.offset_of.is_none() && pr.superimposed_of.is_none()).cloned().collect()
}

/// The profile grips of the drawn views `anchors` (the view's name as
/// tagged, and one of its drawn entities), in the order given.
pub(super) fn grips_for(p: &Project, anchors: impl IntoIterator<Item = (String, Handle)>) -> (Vec<PluginGrip>, HashMap<u64, ProfDeclared>) {
    let mut grips = Vec::new();
    let mut declared = HashMap::new();
    let views = p.profile_views();
    'views: for (name, anchor) in anchors {
        let Some(v) = views.iter().find(|v| v.name.eq_ignore_ascii_case(&name)) else { continue };
        let Ok(data) = p.alignment(&v.alignment) else { continue };
        let Ok(a) = Alignment::new(&data) else { continue };
        let profiles = p.profiles(&v.alignment);
        let f = Frame::new(&a, &profiles, v);
        let mut add = |grips: &mut Vec<PluginGrip>, profile: &str, kind: ProfKind, point: (f64, f64), pvis: Option<&[Pvi]>| {
            let id = grip_id(&v.name, profile, kind);
            let (shape, axis) = match kind {
                ProfKind::Pvi(_) => (PluginGripShape::Circle, None),
                ProfKind::Curve(_) => (PluginGripShape::Triangle, Some([0.0, 1.0, 0.0])),
                ProfKind::View => (PluginGripShape::Square, None),
            };
            grips.push(PluginGrip { grip_id: id, anchor: Some(anchor), point: [point.0, point.1, 0.0], axis, shape, xy_plane: false });
            declared.insert(id, ProfDeclared { view: v.name.clone(), profile: profile.to_owned(), kind, anchor, fingerprint: fingerprint(v, &f, pvis) });
        };
        add(&mut grips, "", ProfKind::View, (v.origin[0], v.origin[1]), None);
        for pr in shown_designs(v, &profiles) {
            let built = Profile::build(&pr.pvis).ok();
            for (i, q) in pr.pvis.iter().enumerate() {
                if grips.len() + 2 > MAX_PROFILE_GRIPS {
                    break 'views;
                }
                if q.station < f.sta0 - 1e-6 || q.station > f.sta1 + 1e-6 {
                    continue;
                }
                add(&mut grips, &pr.name, ProfKind::Pvi(i), f.xy(v, q.station, q.elevation), Some(&pr.pvis));
                // The triangle: on the curve at the PVI's station, clear of
                // the PVI's own circle by the curve's offset.
                if let (Some(VCurve::Parabola { .. }), Some(z)) = (&q.curve, built.as_ref().and_then(|b| b.elevation_at(q.station))) {
                    if curve_length(&pr.pvis, i, z).is_ok() {
                        add(&mut grips, &pr.name, ProfKind::Curve(i), f.xy(v, q.station, z), Some(&pr.pvis));
                    }
                }
            }
        }
    }
    (grips, declared)
}

/// Check the declaration against the drawing and the project and start the
/// drag; a grip that no longer matches is refused with the one sentence.
pub(super) fn begin(host: &mut dyn HostApi, decl: &ProfDeclared) -> Result<ProfDrag, String> {
    let stale = || super::grip_pis::stale_grip(&format!("profile view '{}'", decl.view));
    match Tag::read(host, decl.anchor) {
        Some(tag) if tag.kind == "PVIEW" && tag.name.eq_ignore_ascii_case(&decl.view) => {}
        _ => return Err(stale()),
    }
    let p = project::current(host).map_err(|e| format!("the grip cannot read the project: {e}"))?;
    let view = p.profile_views().into_iter().find(|v| v.name.eq_ignore_ascii_case(&decl.view)).ok_or_else(stale)?;
    let a = Alignment::new(&p.alignment(&view.alignment)?).map_err(|e| format!("'{}' doesn't build: {e}", view.alignment))?;
    let profiles = p.profiles(&view.alignment);
    let frame = Frame::new(&a, &profiles, &view);
    let pvis = match decl.kind {
        ProfKind::View => Vec::new(),
        _ => shown_designs(&view, &profiles).into_iter().find(|pr| pr.name.eq_ignore_ascii_case(&decl.profile)).ok_or_else(stale)?.pvis,
    };
    let now = fingerprint(&view, &frame, (decl.kind != ProfKind::View).then_some(pvis.as_slice()));
    if now != decl.fingerprint {
        return Err(stale());
    }
    Ok(ProfDrag { declared: decl.clone(), view, frame, a, pvis, noted: false })
}

impl ProfDrag {
    fn xy(&self, q: &Pvi) -> [f64; 3] {
        let (x, y) = self.frame.xy(&self.view, q.station, q.elevation);
        [x, y, 0.0]
    }

    /// The profile `pvis` give, as it would be drawn in the view: the curves
    /// too when it builds, else the grade lines.
    fn profile_wire(&self, pvis: &[Pvi], color: [f32; 4]) -> PreviewWire {
        let pts: Vec<[f64; 3]> = match Profile::build(pvis) {
            Ok(b) => b
                .polylines(5.0)
                .into_iter()
                .flatten()
                .filter(|(s, _)| *s >= self.frame.sta0 - 1e-6 && *s <= self.frame.sta1 + 1e-6)
                .map(|(s, z)| {
                    let (x, y) = self.frame.xy(&self.view, s, z);
                    [x, y, 0.0]
                })
                .collect(),
            Err(_) => pvis.iter().map(|q| self.xy(q)).collect(),
        };
        PreviewWire::Polyline { points: pts, color: Some(color) }
    }

    /// The edit a drop at `pt` makes: the new PVIs and the value to show
    /// beside the cursor, or why the drop is refused.
    fn edit(&self, pt: [f64; 3]) -> Result<(Vec<Pvi>, String), String> {
        let shown = |s: f64| crate::draw::format_station(self.a.internal_to_station(s), 2);
        match self.declared.kind {
            ProfKind::Pvi(i) => {
                let (s, z) = self.frame.sta_z(&self.view, pt[0], pt[1]);
                let (s0, s1) = (self.a.internal_start(), self.a.internal_start() + self.a.length);
                let s = super::profile::snap_to_alignment_end(s, s0, s1);
                if s < s0 - 1e-6 || s > s1 + 1e-6 {
                    return Err(format!("station {} is off the alignment", shown(s)));
                }
                let moved = profile_edit::move_to(&self.pvis, i, s, z).map_err(|e| e.message(&shown))?;
                Ok((moved, format!("{} {z:.2}", shown(s))))
            }
            ProfKind::Curve(i) => {
                let q = self.pvis.get(i).ok_or("the profile has no such PVI")?;
                // The axis is vertical: only the cursor's height counts.
                let (x, _) = self.frame.xy(&self.view, q.station, q.elevation);
                let (_, z) = self.frame.sta_z(&self.view, x, pt[1]);
                let l = curve_length(&self.pvis, i, z)?;
                let set = profile_edit::set_curve(&self.pvis, i, Some(VCurve::Parabola { length: Some(l), k: None })).map_err(|e| e.message(&shown))?;
                Ok((set, format!("L {l:.2}")))
            }
            ProfKind::View => Ok((Vec::new(), String::new())),
        }
    }

    /// The preview at the cursor, and a refusal to tell (once).
    pub(super) fn moving(&mut self, pt: [f64; 3]) -> (Vec<PreviewWire>, Option<String>) {
        if self.declared.kind == ProfKind::View {
            let (w, h) = (self.frame.sta1 - self.frame.sta0, (self.frame.top - self.frame.datum) * self.view.vexag);
            return (frame_wires(pt, Some(w), Some(h), false), None);
        }
        let h = crate::station_pick::mark_size();
        match self.edit(pt) {
            Ok((pvis, value)) => {
                let mut wires = vec![self.profile_wire(&pvis, TICK)];
                wires.extend(stroke_text(&value, [pt[0] + h, pt[1] + h], h, TICK));
                (wires, None)
            }
            // Red: letting go here changes nothing. The profile is shown
            // as it stays.
            Err(e) => {
                let wires = refused(vec![self.profile_wire(&self.pvis, TICK)]);
                let note = (!self.noted).then_some(e);
                self.noted = true;
                (wires, note)
            }
        }
    }

    /// The typed command a settle at `pt` runs; `Ok(None)` when nothing
    /// moved.
    pub(super) fn settle(&self, pt: [f64; 3]) -> Result<Option<Settle>, String> {
        let handle = format!("#{:X}", u64::from(self.declared.anchor));
        let name = self.declared.profile.replace(' ', "_");
        match self.declared.kind {
            ProfKind::View => {
                let o = self.view.origin;
                if (pt[0] - o[0]).hypot(pt[1] - o[1]) < 1e-6 {
                    return Ok(None);
                }
                Ok(Some(Settle::Move(format!("{handle} FROM={}:{} TO={}:{} YES", o[0], o[1], pt[0], pt[1]))))
            }
            ProfKind::Pvi(i) => {
                let (moved, _) = self.edit(pt)?;
                let (was, now) = (&self.pvis[i], &moved[i]);
                if (was.station - now.station).abs() < 5e-5 && (was.elevation - now.elevation).abs() < 5e-5 {
                    return Ok(None);
                }
                let st = |s: f64| self.a.internal_to_station(s);
                Ok(Some(Settle::PviMove(format!("FROM={:.4} AT={:.4}:{:.4} NAME={name} {handle}", st(was.station), st(now.station), now.elevation))))
            }
            ProfKind::Curve(i) => {
                let (set, _) = self.edit(pt)?;
                let Some(VCurve::Parabola { length: Some(l), .. }) = set[i].curve else { return Ok(None) };
                Ok(Some(Settle::PviCurve(format!("{name} ALIGN={} STA={:.4} L={l}", self.view.alignment.replace(' ', "_"), self.a.internal_to_station(set[i].station)))))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::AlignmentData;

    /// A 400 m line, a view at (1000, 500) with vexag 10 and datum 100, and
    /// a profile: 0/100, 200/110 with a 80 m parabola, 400/104.
    fn drag(kind: ProfKind) -> ProfDrag {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { name: Some("Main Road".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut view = ProfileView::new("V 1", "Main Road", [1000.0, 500.0]);
        (view.vexag, view.datum, view.height) = (10.0, Some(100.0), Some(20.0));
        let mut pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 110.0), Pvi::new(400.0, 104.0)];
        pvis[1].curve = Some(VCurve::Parabola { length: Some(80.0), k: None });
        let frame = Frame::new(&a, &[], &view);
        let declared = ProfDeclared { view: "V 1".into(), profile: "FG 1".into(), kind, anchor: Handle::new(0x2A), fingerprint: 0 };
        ProfDrag { declared, view, frame, a, pvis, noted: false }
    }

    #[test]
    fn a_pvi_drag_previews_the_profile_and_settles_as_rd_pvimove() {
        let mut d = drag(ProfKind::Pvi(1));
        // Station 220, elevation 108: 220 m right of the corner, 80 up.
        let pt = [1220.0, 580.0, 0.0];
        let (wires, note) = d.moving(pt);
        assert!(note.is_none() && wires.len() > 1, "the profile and the readout");
        assert_eq!(d.settle(pt).unwrap(), Some(Settle::PviMove("FROM=200.0000 AT=220.0000:108.0000 NAME=FG_1 #2A".into())));
        // Past its neighbour: red, told once, and the settle refuses.
        let past = [1450.0, 580.0, 0.0];
        let (wires, note) = d.moving(past);
        assert!(note.is_some(), "the reason, once");
        assert!(matches!(&wires[0], PreviewWire::Polyline { color: Some(c), .. } if *c == crate::station_pick::REFUSED));
        assert!(d.moving(past).1.is_none(), "not on every move");
        assert!(d.settle(past).is_err());
        // Dropped where it was: nothing to run.
        assert_eq!(d.settle([1200.0, 600.0, 0.0]).unwrap(), None);
    }

    #[test]
    fn a_curve_triangle_slides_the_length() {
        let mut d = drag(ProfKind::Curve(1));
        // A = -0.03 - 0.05 = -0.08; an 80 m curve sits 0.8 m under the PVI.
        assert_eq!(curve_length(&d.pvis, 1, 109.2).unwrap(), 80.0);
        // Pulled down to 108.8 (1.2 m under): 120 m. The axis is vertical,
        // so the cursor's x does not matter.
        let pt = [1333.0, 588.0, 0.0];
        assert!(d.moving(pt).1.is_none());
        assert_eq!(d.settle(pt).unwrap(), Some(Settle::PviCurve("FG_1 ALIGN=Main_Road STA=200.0000 L=120".into())));
        // Above a crest's PVI there is no curve: refused, never guessed.
        let (_, note) = d.moving([1200.0, 605.0, 0.0]);
        assert!(note.unwrap().contains("other side of the PVI"));
        // Longer than its tangents allow: the engine's own refusal.
        assert!(d.settle([1200.0, 540.0, 0.0]).is_err());
    }

    #[test]
    fn the_corner_square_moves_the_view() {
        let mut d = drag(ProfKind::View);
        let (wires, note) = d.moving([1100.0, 450.0, 0.0]);
        assert!(note.is_none());
        match &wires[0] {
            PreviewWire::Polyline { points, .. } => assert_eq!(points[2], [1500.0, 650.0, 0.0], "the frame: 400 m by 20 m x 10"),
            other => panic!("{other:?}"),
        }
        assert_eq!(d.settle([1100.0, 450.0, 0.0]).unwrap(), Some(Settle::Move("#2A FROM=1000:500 TO=1100:450 YES".into())));
        assert_eq!(d.settle([1000.0, 500.0, 0.0]).unwrap(), None);
    }
    /// A long profile's drag (the user's "super slow", U7): `km` of line,
    /// `n` PVIs each with a parabola, PVI `n / 2` grabbed.
    fn long_drag(km: f64, n: usize) -> ProfDrag {
        let len = km * 1000.0;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
        let a = Alignment::new(&AlignmentData { name: Some("Main Road".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut view = ProfileView::new("V 1", "Main Road", [1000.0, 500.0]);
        (view.vexag, view.datum, view.height) = (10.0, Some(90.0), Some(40.0));
        let step = len / (n - 1) as f64;
        let mut pvis: Vec<Pvi> = (0..n).map(|i| Pvi::new(i as f64 * step, 100.0 + if i % 2 == 0 { 0.0 } else { 0.5 })).collect();
        for q in &mut pvis[1..n - 1] {
            q.curve = Some(VCurve::Parabola { length: Some(step * 0.6), k: None });
        }
        let frame = Frame::new(&a, &[], &view);
        let declared = ProfDeclared { view: "V 1".into(), profile: "FG 1".into(), kind: ProfKind::Pvi(n / 2), anchor: Handle::new(0x2A), fingerprint: 0 };
        ProfDrag { declared, view, frame, a, pvis, noted: false }
    }

    /// U7's budget: a move's preview is built in well under 8 ms, on a
    /// long profile and in a debug build too (measured: about 0.005 ms in
    /// release for 1 km and 30 PVIs, see docs/lag-check.md). The preview
    /// stays one profile polyline plus the readout's strokes.
    #[test]
    fn a_pvi_move_on_a_long_profile_is_far_inside_the_8_ms_budget() {
        let mut d = long_drag(1.0, 30);
        let s = d.pvis[15].station;
        let (x0, y0) = d.frame.xy(&d.view, s, 100.0);
        let moves = 200;
        let t = std::time::Instant::now();
        for k in 0..moves {
            let (wires, note) = d.moving([x0 + (k % 7) as f64 * 0.3, y0 + (k % 5) as f64 * 0.2, 0.0]);
            assert!(note.is_none());
            assert!(matches!(&wires[0], PreviewWire::Polyline { points, .. } if points.len() > 30 && points.len() < 400), "the whole profile, at a 5 m curve step");
            assert!(wires.len() < 40, "and a short readout");
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / moves as f64;
        assert!(ms < 8.0, "{ms:.3} ms per move");
    }

    /// The per-move cost, printed: `cargo test -p civil_plugin --release
    /// bench_pvi_move -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn bench_pvi_move() {
        for (km, n) in [(1.0, 30), (10.0, 300)] {
            let mut d = long_drag(km, n);
            let s = d.pvis[n / 2].station;
            let (x0, y0) = d.frame.xy(&d.view, s, 100.0);
            let moves = 2000;
            let (mut wires, mut points) = (0, 0);
            let t = std::time::Instant::now();
            for k in 0..moves {
                let (w, _) = d.moving([x0 + (k % 7) as f64 * 0.3, y0 + (k % 5) as f64 * 0.2, 0.0]);
                wires = w.len();
                points = w.iter().map(|w| match w { PreviewWire::Polyline { points, .. } => points.len(), _ => 0 }).sum();
                std::hint::black_box(&w);
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / moves as f64;
            println!("{km} km, {n} PVIs: {ms:.4} ms per move, {wires} wires, {points} points");
        }
    }
}
