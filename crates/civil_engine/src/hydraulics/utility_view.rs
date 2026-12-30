// SPDX-License-Identifier: GPL-3.0-or-later
//! The integrated utilities designer's geometry (U4): every network along
//! and across one alignment, in profile and in a cross section, at the
//! parts' outside sizes. Headless: the Utilities window
//! (`civil-editor --utilities`) draws what these functions return, so the
//! tests check the numbers, not pixels.
//!
//! Not from Road. Stations here are the alignment's **internal** stations
//! (as [`crate::profile::Profile::elevation_at`] takes them); a station
//! shown to the user goes through `internal_to_station`.
//!
//! - **Profile.** A pipe that crosses the alignment's plan line at an angle
//!   (sin θ ≥ 0.05) is an ellipse at the crossing: half-width
//!   OD / (2 sin θ) along the station axis, half-height OD / 2 (the window
//!   multiplies heights by its vertical exaggeration), as the plugin's
//!   profile views draw it (`pipedraw.rs`). A pipe that does not cross is
//!   drawn along the alignment when its network's alignment is this one or
//!   both its ends lie within [`ALONG_BAND`] m of it: its invert line by the
//!   stations of its profile vertices, with its rise and wall. Structures
//!   of those networks (or within the band) are drawn floor to rim at their
//!   outside width.
//! - **Section.** At a station, the cut line square to the alignment
//!   ([`cut_line`]); every pipe whose plan segment it crosses is a circle
//!   (or box) at its offset and invert. Cover is ground minus outside crown.
//!   Each pair of neighbours (by offset) gets its clear distance outside to
//!   outside and the rule that applies: the vertical rule when one sits
//!   above the other (their outside widths overlap), the horizontal rule
//!   otherwise ([`neighbour_gaps`]).

use super::interference::Clearances;
use super::pipecalc::NetResults;
use super::pipenet::{NetKind, PipeNetwork, PipeShape};
use super::waternet;
use crate::alignment::{Alignment, Side};
use crate::Point;

/// A pipe whose ends both lie this close (m) to the alignment, and does
/// not cross it, is drawn along it in the profile.
pub const ALONG_BAND: f64 = 15.0;
/// Least sin θ of a crossing drawn as an ellipse (as the profile views).
pub const MIN_SIN: f64 = 0.05;

/// One network as the views read it.
#[derive(Debug, Clone, Copy)]
pub struct ViewNet<'a> {
    pub name: &'a str,
    pub net: &'a PipeNetwork,
    pub results: Option<&'a NetResults>,
}

/// Internal station and signed offset (right positive) of plan point
/// (x = easting, y = northing) on `a`.
pub fn station_offset(a: &Alignment, x: f64, y: f64) -> Option<(f64, f64)> {
    a.station_offset(Point::new(y, x)).map(|(s, o)| (a.station_to_internal(s), o))
}

/// Plan point (x, y) at internal station `s` and offset `o` (right
/// positive).
pub fn point_at(a: &Alignment, s: f64, o: f64) -> Option<(f64, f64)> {
    let st = a.internal_to_station(s);
    let (c, left) = a.orthogonal_at_station(st, Side::Left).ok()?;
    // Left is negative offset: the point is `o` along the right normal.
    Some((c.e - left.e * o, c.n - left.n * o))
}

/// Where pipe `i` crosses `a`'s plan line: the fraction along it (from
/// its upstream face), the internal station, and sin θ of the angle
/// between pipe and alignment. `None` when it does not cross (or runs
/// nearly along it). The same search as the plugin's profile views.
pub fn crossing(a: &Alignment, net: &PipeNetwork, i: usize) -> Option<(f64, f64, f64)> {
    let (p0, p1) = net.pipe_points(i)?;
    let at = |u: f64| (p0[0] + (p1[0] - p0[0]) * u, p0[1] + (p1[1] - p0[1]) * u);
    let off = |u: f64| {
        let (x, y) = at(u);
        a.station_offset(Point::new(y, x)).map(|(_, o)| o)
    };
    const N: usize = 32;
    let mut prev: Option<(f64, f64)> = None;
    for k in 0..=N {
        let u = k as f64 / N as f64;
        let Some(o) = off(u) else {
            prev = None;
            continue;
        };
        if let Some((u0, o0)) = prev {
            if o0 == 0.0 || o0.signum() != o.signum() || o == 0.0 {
                let (mut lo, mut hi, mut olo) = (u0, u, o0);
                for _ in 0..60 {
                    let mid = (lo + hi) / 2.0;
                    let Some(om) = off(mid) else { break };
                    if om == 0.0 {
                        lo = mid;
                        hi = mid;
                        break;
                    }
                    if om.signum() == olo.signum() {
                        lo = mid;
                        olo = om;
                    } else {
                        hi = mid;
                    }
                }
                let u = (lo + hi) / 2.0;
                let (x, y) = at(u);
                let (st, _) = a.station_offset(Point::new(y, x))?;
                let (_, left) = a.orthogonal_at_station(st, Side::Left).ok()?;
                let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]).max(1e-12);
                let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
                let sin = (left.e * ux + left.n * uy).abs();
                return (sin >= MIN_SIN).then(|| (u, a.station_to_internal(st), sin));
            }
        }
        prev = Some((u, o));
    }
    None
}

/// The alignments (by name) whose plan line one of `net`'s pipes crosses.
pub fn crossed_alignments(alignments: &[(String, Alignment)], net: &PipeNetwork) -> Vec<String> {
    alignments.iter().filter(|(_, a)| (0..net.pipes.len()).any(|i| crossing(a, net, i).is_some())).map(|(n, _)| n.clone()).collect()
}

/// A pipe drawn along the alignment.
#[derive(Debug, Clone, PartialEq)]
pub struct AlongPipe {
    pub net: usize,
    pub pipe: usize,
    /// `[internal station, invert]` along its profile.
    pub pts: Vec<[f64; 2]>,
    pub rise: f64,
    pub wall: f64,
    pub kind: NetKind,
    /// HGL at its two ends (analysed networks).
    pub hgl: Option<[[f64; 2]; 2]>,
}

/// A structure drawn in the profile.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfStructure {
    pub net: usize,
    pub structure: usize,
    pub station: f64,
    /// Floor (lowest invert less the sump).
    pub bottom: f64,
    pub rim: f64,
    /// Half its outside width (an end structure: 0.25 m).
    pub half_width: f64,
    /// Its lowest invert (the invert grip).
    pub invert: Option<f64>,
    /// A water node (drawn as a marker at its centre line).
    pub water: bool,
}

/// A pipe crossing the alignment, as an ellipse.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossEllipse {
    pub net: usize,
    pub pipe: usize,
    pub station: f64,
    /// Centre elevation (invert + inside rise / 2).
    pub zc: f64,
    pub invert: f64,
    /// Outside half-width along the station axis: OD / (2 sin θ).
    pub half_w: f64,
    /// Outside half-height: OD / 2.
    pub half_h: f64,
    /// The same at the inside size.
    pub in_half_w: f64,
    pub in_half_h: f64,
    pub sin: f64,
    pub kind: NetKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileGeom {
    pub along: Vec<AlongPipe>,
    pub structures: Vec<ProfStructure>,
    pub crossings: Vec<CrossEllipse>,
}

impl ProfileGeom {
    /// Station and elevation extents of everything in it: (s0, s1, z0, z1).
    pub fn extents(&self) -> Option<(f64, f64, f64, f64)> {
        let mut e: Option<(f64, f64, f64, f64)> = None;
        let mut add = |s: f64, z: f64| {
            if !(s.is_finite() && z.is_finite()) {
                return;
            }
            e = Some(match e {
                None => (s, s, z, z),
                Some((a, b, c, d)) => (a.min(s), b.max(s), c.min(z), d.max(z)),
            });
        };
        for p in &self.along {
            for v in &p.pts {
                add(v[0], v[1] - p.wall);
                add(v[0], v[1] + p.rise + p.wall);
            }
        }
        for s in &self.structures {
            add(s.station - s.half_width, s.bottom);
            add(s.station + s.half_width, s.rim);
        }
        for c in &self.crossings {
            add(c.station - c.half_w, c.zc - c.half_h);
            add(c.station + c.half_w, c.zc + c.half_h);
        }
        e
    }
}

/// Whether network `net` is drawn along alignment `name`.
fn on(net: &PipeNetwork, name: &str) -> bool {
    !net.alignment.trim().is_empty() && net.alignment.eq_ignore_ascii_case(name)
}

/// The profile along alignment `a` (named `name`) of every network.
pub fn profile_geom(a: &Alignment, name: &str, nets: &[ViewNet]) -> ProfileGeom {
    let mut g = ProfileGeom::default();
    for (k, v) in nets.iter().enumerate() {
        let net = v.net;
        let own = on(net, name);
        let near = |x: f64, y: f64| station_offset(a, x, y).filter(|(_, o)| own || o.abs() <= ALONG_BAND);
        let mut struct_shown = vec![false; net.structures.len()];
        for (i, p) in net.pipes.iter().enumerate() {
            if let Some((u, st, sin)) = crossing(a, net, i) {
                if !own {
                    let inv = net.invert_at(i, u);
                    let zc = inv + p.shape.rise() / 2.0;
                    g.crossings.push(CrossEllipse {
                        net: k,
                        pipe: i,
                        station: st,
                        zc,
                        invert: inv,
                        half_w: p.outside_span() / 2.0 / sin,
                        half_h: p.outside_rise() / 2.0,
                        in_half_w: p.shape.span() / 2.0 / sin,
                        in_half_h: p.shape.rise() / 2.0,
                        sin,
                        kind: net.kind,
                    });
                    continue;
                }
            }
            let Some((e0, e1)) = net.pipe_points(i) else { continue };
            let (Some(_), Some(_)) = (near(e0[0], e0[1]), near(e1[0], e1[1])) else { continue };
            let pts: Vec<[f64; 2]> = net
                .profile_points(i)
                .into_iter()
                .filter_map(|q| waternet::point_along(net, i, q[0]).and_then(|xy| station_offset(a, xy[0], xy[1])).map(|(s, _)| [s, q[1]]))
                .collect();
            if pts.len() < 2 {
                continue;
            }
            let hgl = v.results.and_then(|r| r.pipe(&p.id)).map(|pr| [[pts[0][0], pr.hgl_up], [pts[pts.len() - 1][0], pr.hgl_dn]]);
            g.along.push(AlongPipe { net: k, pipe: i, pts, rise: p.shape.rise(), wall: p.wall_t(), kind: net.kind, hgl });
            if let Some((sa, sb)) = net.ends(i) {
                struct_shown[sa] = true;
                struct_shown[sb] = true;
            }
        }
        for (si, s) in net.structures.iter().enumerate() {
            let Some((st, o)) = station_offset(a, s.x, s.y) else { continue };
            if !(struct_shown[si] || own || o.abs() <= ALONG_BAND) {
                continue;
            }
            let water = !net.kind.gravity();
            // A water node: no invert grip; its marker sits at its centre line.
            let invert = if water { None } else { net.lowest_invert(si) };
            let bottom = if water { waternet::node_centre(net, si) } else { net.bottom(si).unwrap_or(s.rim - 1.0) };
            let half_width = if s.outside() > 0.0 { s.outside() / 2.0 } else { 0.25 };
            g.structures.push(ProfStructure { net: k, structure: si, station: st, bottom, rim: s.rim, half_width, invert, water });
        }
    }
    g
}

/// The cut line at internal station `s`, `half` m each side: its left and
/// right ends (x, y), left at offset −half.
pub fn cut_line(a: &Alignment, s: f64, half: f64) -> Option<([f64; 2], [f64; 2])> {
    let l = point_at(a, s, -half)?;
    let r = point_at(a, s, half)?;
    Some(([l.0, l.1], [r.0, r.1]))
}

/// A pipe cut by the section.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionCut {
    pub net: usize,
    pub pipe: usize,
    /// Right positive.
    pub offset: f64,
    pub invert: f64,
    pub shape: PipeShape,
    pub wall: f64,
    pub kind: NetKind,
    /// Ground minus outside crown (`None`: no ground there).
    pub cover: Option<f64>,
    /// Plan point of the cut.
    pub x: f64,
    pub y: f64,
}

impl SectionCut {
    /// Centre elevation.
    pub fn zc(&self) -> f64 {
        self.invert + self.shape.rise() / 2.0
    }
    /// Outside crown.
    pub fn top(&self) -> f64 {
        self.invert + self.shape.rise() + self.wall
    }
    /// Outside bottom.
    pub fn bottom(&self) -> f64 {
        self.invert - self.wall
    }
    /// Outside half-width and half-height.
    pub fn half(&self) -> (f64, f64) {
        (self.shape.span() / 2.0 + self.wall, self.shape.rise() / 2.0 + self.wall)
    }
    pub fn circular(&self) -> bool {
        matches!(self.shape, PipeShape::Circular { .. })
    }
}

/// Every pipe of `nets` the cut line at internal station `s` (`half` m
/// each side) crosses, by offset. `ground` gives the cover.
pub fn section_cuts(a: &Alignment, s: f64, half: f64, nets: &[ViewNet], ground: Option<&dyn Fn(f64, f64) -> Option<f64>>) -> Vec<SectionCut> {
    let Some((l, r)) = cut_line(a, s, half) else { return Vec::new() };
    let (dx, dy) = (r[0] - l[0], r[1] - l[1]);
    let mut out = Vec::new();
    for (k, v) in nets.iter().enumerate() {
        let net = v.net;
        for (i, p) in net.pipes.iter().enumerate() {
            let Some((pa, pb)) = net.pipe_points(i) else { continue };
            let (ex, ey) = (pb[0] - pa[0], pb[1] - pa[1]);
            let den = dx * ey - dy * ex;
            if den.abs() < 1e-12 {
                continue;
            }
            let (wx, wy) = (pa[0] - l[0], pa[1] - l[1]);
            let t = (wx * ey - wy * ex) / den;
            let u = (wx * dy - wy * dx) / den;
            if !(-1e-9..=1.0 + 1e-9).contains(&t) || !(-1e-9..=1.0 + 1e-9).contains(&u) {
                continue;
            }
            let (x, y) = (l[0] + t * dx, l[1] + t * dy);
            let offset = -half + t * 2.0 * half;
            let invert = net.invert_at(i, u.clamp(0.0, 1.0));
            let mut c = SectionCut { net: k, pipe: i, offset, invert, shape: p.shape, wall: p.wall_t(), kind: net.kind, cover: None, x, y };
            c.cover = ground.and_then(|g| g(x, y)).filter(|g| g.is_finite()).map(|g| g - c.top());
            out.push(c);
        }
    }
    out.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    out
}

/// The clear distance between two neighbours in a section.
#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    /// Indices into the cuts.
    pub a: usize,
    pub b: usize,
    /// Outside to outside (negative: they overlap).
    pub clear: f64,
    /// The rule that applies.
    pub required: f64,
    /// One above the other (the vertical rule) or side by side.
    pub vertical: bool,
}

impl Gap {
    pub fn ok(&self) -> bool {
        self.clear >= self.required - 1e-9
    }
}

/// Outside-to-outside clear distance of two cuts: circles by their
/// centres, boxes (or a box and a circle) by their outside rectangles.
pub fn clear_between(a: &SectionCut, b: &SectionCut) -> f64 {
    let (ha, hb) = (a.half(), b.half());
    let (dx, dz) = ((b.offset - a.offset).abs(), (b.zc() - a.zc()).abs());
    if a.circular() && b.circular() {
        dx.hypot(dz) - ha.1 - hb.1
    } else {
        let gx = dx - ha.0 - hb.0;
        let gz = dz - ha.1 - hb.1;
        if gx > 0.0 && gz > 0.0 { gx.hypot(gz) } else { gx.max(gz) }
    }
}

/// The gaps between each cut and its next neighbour by offset, and
/// between pipes stacked one over the other (within each other's outside
/// width), with the rule of their kinds.
pub fn neighbour_gaps(cuts: &[SectionCut], rules: &Clearances) -> Vec<Gap> {
    let mut out: Vec<Gap> = Vec::new();
    for i in 0..cuts.len() {
        for j in i + 1..cuts.len() {
            let (a, b) = (&cuts[i], &cuts[j]);
            let vertical = (b.offset - a.offset).abs() < a.half().0 + b.half().0;
            // Neighbours: the next by offset, or any one stacked above.
            if !(j == i + 1 || vertical) {
                continue;
            }
            let rule = rules.pair(a.kind, b.kind);
            let required = if vertical { rule.vertical } else { rule.horizontal };
            out.push(Gap { a: i, b: j, clear: clear_between(a, b), required, vertical });
        }
    }
    out
}

/// `[offset, elevation]` samples of `surface` along the cut at internal
/// station `s`, every `step` m (where the surface has a value).
pub fn section_ground(a: &Alignment, s: f64, half: f64, step: f64, surface: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<[f64; 2]> {
    let n = ((2.0 * half / step.max(0.01)).ceil() as usize).clamp(2, 4000);
    (0..=n)
        .filter_map(|k| {
            let o = -half + 2.0 * half * k as f64 / n as f64;
            let (x, y) = point_at(a, s, o)?;
            surface(x, y).filter(|z| z.is_finite()).map(|z| [o, z])
        })
        .collect()
}

/// `[internal station, elevation]` samples of `surface` along `a`, every
/// `step` m.
pub fn profile_ground(a: &Alignment, step: f64, surface: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<[f64; 2]> {
    let s0 = a.internal_start();
    let len = a.length;
    let n = ((len / step.max(0.01)).ceil() as usize).clamp(1, 20000);
    (0..=n)
        .filter_map(|k| {
            let s = s0 + len * k as f64 / n as f64;
            let (x, y) = point_at(a, s, 0.0)?;
            surface(x, y).filter(|z| z.is_finite()).map(|z| [s, z])
        })
        .collect()
}
