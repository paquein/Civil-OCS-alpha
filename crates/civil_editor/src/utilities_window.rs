// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --utilities`: the integrated utilities designer (U4).
//! Storm, sanitary and water networks of a project seen together along one
//! alignment, so their elevations, diameters and materials relate:
//!
//! - **Plan** (top left): every network at its true outside diameter,
//!   coloured by kind (storm blue, sanitary orange, water cyan), its
//!   structures, the alignment, the section's cut line and the conflict
//!   markers; a click selects a pipe or structure and picks the station.
//! - **Profile** (bottom left) along the chosen alignment: the existing
//!   ground and the design (finished) profile, every pipe running along it
//!   at its true outside size with its structures, every pipe crossing it
//!   as an ellipse at the crossing elevation (OD / 2 sin θ wide, OD / 2
//!   high, under the vertical exaggeration), HGL lines of analysed
//!   networks, the conflict markers, and, with a pipe selected, dashed
//!   clearance envelopes at the rule distance. Grips: a structure's invert
//!   and rim, each pipe end's invert; drag one to change it. A click
//!   elsewhere picks the section's station.
//! - **Section** (bottom right) at the picked station (or stepped with the
//!   slider and arrows): the ground and finished lines and every pipe cut,
//!   at its true outside size, offset and elevation, labelled (kind, size,
//!   material, invert / crown, cover), with the clear distance to each
//!   neighbour against the rule.
//! - **3D** (top right): an orbit of the centre lines and the structure
//!   cylinders as wireframe (drag to turn it).
//!
//! On the left the networks, the selected part's properties (size from the
//! catalog list, material, inverts, rim, sump, drop; for a water pipe the
//! lowered range of `RD_WATERLOWER`) and the problems list (click one to
//! zoom to it). Every edit reruns, for the network it changed, the
//! hydraulic analysis (slopes, cover, velocity), and the interference check
//! for the pipes and structures it moved only
//! ([`civil_engine::hydraulics::interference::check_nets_focus`]); the
//! other findings are kept. Undo / Redo (Ctrl+Z / Ctrl+Y).
//!
//! Save writes the changed networks as one version-history save
//! ([`civil_engine::history::apply_networks`]): the plugin's watcher sees it
//! and redraws the networks' plan, 3D, profile and section views in OCS and
//! reruns the saved conflict check. Discard drops every change; closing
//! with unsaved changes asks (Save and close, Discard, Cancel).

use std::path::{Path, PathBuf};

use civil_engine::alignment::Alignment;
use civil_engine::history;
use civil_engine::hydraulics::interference::{self as itf, Clearances, Conflict, ConflictType, Part, PartRef};
use civil_engine::hydraulics::pipecalc::{self, NetResults};
use civil_engine::hydraulics::pipenet::{self, NetKind, PipeNetwork};
use civil_engine::hydraulics::utility_view::{self as uv, ViewNet};
use civil_engine::hydraulics::waternet::{self, Lower};
use civil_engine::profile::{Profile, Source};
use civil_engine::project::Project;
use civil_engine::surface::{SurfaceData, TinIndex};
use civil_engine::Point;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::control::{self, Kind, Named};
use crate::drive::Driver;
use crate::{screenshot, theme, ui_kit};

/// Half the section's width (m) each side of the alignment.
pub const SECTION_HALF: f64 = 20.0;
/// A grip is picked within this many points.
const GRIP_PX: f32 = 7.0;
/// The station arrows' step (m).
const STEP: f64 = 5.0;

pub const STORM: Color32 = theme::UTIL_STORM;
pub const SANITARY: Color32 = theme::UTIL_SANITARY;
pub const WATER: Color32 = theme::UTIL_WATER;

pub fn kind_color(k: NetKind) -> Color32 {
    match k {
        NetKind::Storm => STORM,
        NetKind::Sanitary => SANITARY,
        NetKind::Water => WATER,
    }
}

pub fn conflict_color(t: ConflictType) -> Color32 {
    match t {
        ConflictType::Hard => theme::DANGER,
        ConflictType::Order => theme::CONFLICT_ORDER,
        ConflictType::Clearance => theme::CONFLICT_CLEARANCE,
        ConflictType::Cover => theme::CONFLICT_COVER,
    }
}

/// One network being edited.
pub struct NetState {
    pub name: String,
    pub net: PipeNetwork,
    /// As saved (Save writes the networks that differ).
    saved: PipeNetwork,
    /// The last quick analysis (HGL and flags).
    pub results: Option<NetResults>,
    /// Its rule findings: "pipe P2: slope 0.30 % under 0.50 %".
    pub rules: Vec<(Option<Sel>, String)>,
}

impl NetState {
    pub fn dirty(&self) -> bool {
        self.net != self.saved
    }
}

/// The selected part: (network, index).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sel {
    Pipe(usize, usize),
    Struct(usize, usize),
}

/// A profile grip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grip {
    /// A structure's lowest invert: moves every pipe end there.
    Invert(usize, usize),
    Rim(usize, usize),
    /// A pipe's start (false) or end (true) invert.
    PipeEnd { net: usize, pipe: usize, end: bool },
}

/// What the last edit rechecked, for the status and the tests.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recheck {
    pub network: String,
    /// The pipes and structures the interference check ran for.
    pub pipes: Vec<String>,
    pub structures: Vec<String>,
    /// Findings kept from before (not touching them) and found again.
    pub kept: usize,
    pub found: usize,
    /// The networks whose rules ran again.
    pub rules_for: Vec<String>,
}

/// One line of the problems list.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub text: String,
    pub sel: Option<Sel>,
    /// Plan point and elevation (conflicts).
    pub at: Option<[f64; 3]>,
    pub kind: Option<ConflictType>,
}

struct Undo {
    net: usize,
    before: PipeNetwork,
    label: String,
}

/// A grip being dragged.
struct Drag {
    grip: Grip,
    /// The network before the drag (one undo step for the whole drag).
    before: PipeNetwork,
}

#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Close,
}

/// A surface kept for the window's life (the index borrows it).
struct Ground {
    surface: &'static SurfaceData,
    index: TinIndex<'static>,
}

impl Ground {
    /// Kept for the window's life: edits' closures take it by reference.
    fn new(s: SurfaceData) -> &'static Self {
        let surface: &'static SurfaceData = Box::leak(Box::new(s));
        Box::leak(Box::new(Ground { surface, index: TinIndex::new(&surface.tin) }))
    }
    pub fn name(&self) -> &str {
        &self.surface.name
    }
    fn at(&self, x: f64, y: f64) -> Option<f64> {
        self.index.elevation_at(Point::new(y, x))
    }
}

/// Stations and elevations on a canvas: x = left + (s − s0)·kx,
/// y = bottom − (z − z0)·kx·ve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfMap {
    pub rect: Rect,
    pub s0: f64,
    pub z0: f64,
    /// Points per metre along the station axis.
    pub kx: f64,
    /// Vertical exaggeration.
    pub ve: f64,
}

impl ProfMap {
    /// The map that fits `(s0, s1, z0, z1)` in `rect` at `ve`, centred.
    pub fn fit(rect: Rect, ext: (f64, f64, f64, f64), ve: f64) -> Self {
        let (mut s0, mut s1, mut z0, mut z1) = ext;
        if s1 - s0 < 1.0 {
            s0 -= 0.5;
            s1 += 0.5;
        }
        if z1 - z0 < 0.5 {
            z0 -= 0.25;
            z1 += 0.25;
        }
        let (ps, pz) = ((s1 - s0) * 0.04, (z1 - z0) * 0.08);
        let (s0, s1, z0, z1) = (s0 - ps, s1 + ps, z0 - pz, z1 + pz);
        let (w, h) = (rect.width().max(10.0) as f64, rect.height().max(10.0) as f64);
        let kx = (w / (s1 - s0)).min(h / ((z1 - z0) * ve));
        // Centre what is left over.
        let sc = s0 - (w / kx - (s1 - s0)) / 2.0;
        let zc = z0 - (h / (kx * ve) - (z1 - z0)) / 2.0;
        ProfMap { rect, s0: sc, z0: zc, kx, ve }
    }
    pub fn p(&self, s: f64, z: f64) -> Pos2 {
        Pos2::new(self.rect.left() + ((s - self.s0) * self.kx) as f32, self.rect.bottom() - ((z - self.z0) * self.kx * self.ve) as f32)
    }
    pub fn s_at(&self, x: f32) -> f64 {
        self.s0 + (x - self.rect.left()) as f64 / self.kx
    }
    pub fn z_at(&self, y: f32) -> f64 {
        self.z0 + (self.rect.bottom() - y) as f64 / (self.kx * self.ve)
    }
    /// An ellipse's screen half-width and half-height (points).
    pub fn half(&self, hw: f64, hh: f64) -> (f32, f32) {
        ((hw * self.kx) as f32, (hh * self.kx * self.ve) as f32)
    }
    /// Zoom by `f` about screen point `at`.
    fn zoom(&mut self, f: f64, at: Pos2) {
        let (s, z) = (self.s_at(at.x), self.z_at(at.y));
        self.kx *= f;
        self.s0 = s - (at.x - self.rect.left()) as f64 / self.kx;
        self.z0 = z - (self.rect.bottom() - at.y) as f64 / (self.kx * self.ve);
    }
    fn pan(&mut self, d: Vec2) {
        self.s0 -= d.x as f64 / self.kx;
        self.z0 += d.y as f64 / (self.kx * self.ve);
    }
}

/// The plan's view: centre and points per metre.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PlanView {
    cx: f64,
    cy: f64,
    k: f64,
}

/// The 3D orbit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Orbit {
    yaw: f64,
    pitch: f64,
}

pub struct UtilApp {
    project: Project,
    pub nets: Vec<NetState>,
    /// Every alignment of the project that builds, by name.
    alignments: Vec<(String, Alignment)>,
    /// The chosen alignment (index into `alignments`).
    pub align: Option<usize>,
    /// Its design profile (the finished line).
    fg: Option<Profile>,
    ground: Option<&'static Ground>,
    finish: Option<&'static Ground>,
    rules: Clearances,
    pub conflicts: Vec<Conflict>,
    pub problems: Vec<Problem>,
    pub selected: Option<Sel>,
    /// The section's internal station.
    pub station: f64,
    pub ve: f64,
    /// The profile's map, fixed while dragging (set by Fit and on open).
    prof_map: Option<ProfMap>,
    plan_view: Option<PlanView>,
    orbit: Orbit,
    /// The last frame's profile map (grips, tests).
    pub last_prof: Option<ProfMap>,
    drag: Option<Drag>,
    undo: Vec<Undo>,
    redo: Vec<Undo>,
    pub last_recheck: Option<Recheck>,
    /// The properties panel's typed texts, by field.
    fields: std::collections::BTreeMap<&'static str, String>,
    fields_for: Option<Sel>,
    pub status: Option<(String, bool)>,
    pending: Option<Pending>,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    allow_close: bool,
}

/// Parse a typed number (a comma decimal is refused, as elsewhere).
fn num(t: &str) -> Option<f64> {
    t.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

impl UtilApp {
    /// The window on project `folder` with no egui context (tests).
    /// `align` picks the alignment (else the focused network's, else the
    /// project's first); `net` selects that network's first pipe.
    pub fn open_folder(folder: PathBuf, align: Option<&str>, net: Option<&str>, shot: Option<screenshot::Task>) -> Result<Self, String> {
        let project = Project::new(folder.file_name().and_then(|n| n.to_str()).unwrap_or("project"), &folder);
        let mut nets = Vec::new();
        for n in pipenet::network_names(&folder) {
            let (real, m) = pipenet::load_network(&folder, &n)?;
            nets.push(NetState { name: real, saved: m.clone(), net: m, results: None, rules: Vec::new() });
        }
        if nets.is_empty() {
            return Err(format!("{} has no pipe networks yet. Make one in OCS: {}", folder.display(), crate::ocs_path::PIPE_NETWORK.path()));
        }
        let focus = match net.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => {
                let names: Vec<&str> = nets.iter().map(|s| s.name.as_str()).collect();
                Some(civil_engine::names::find_named(&names, n).ok_or_else(|| format!("No pipe network '{n}' ({})", names.join(", ")))?)
            }
            None => None,
        };
        let alignments: Vec<(String, Alignment)> = project
            .alignments()
            .into_iter()
            .filter_map(|d| {
                let name = d.name.clone()?;
                Alignment::new(&d).ok().map(|a| (name, a))
            })
            .collect();
        let names: Vec<&str> = alignments.iter().map(|(n, _)| n.as_str()).collect();
        let align_ix = match align.map(str::trim).filter(|a| !a.is_empty()) {
            Some(a) => Some(civil_engine::names::find_named(&names, a).ok_or_else(|| format!("No alignment '{a}' in the project ({})", names.join(", ")))?),
            None => {
                let own = focus.map(|k| nets[k].net.alignment.clone()).into_iter().chain(nets.iter().map(|n| n.net.alignment.clone())).find(|a| !a.trim().is_empty());
                own.and_then(|a| civil_engine::names::find_named(&names, &a)).or(if alignments.is_empty() { None } else { Some(0) })
            }
        };
        let (rules, _) = itf::load_clearances(&folder).unwrap_or_default();
        let surfaces = project.surfaces();
        let pick = |want: &str| -> Option<SurfaceData> {
            let sn: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
            civil_engine::names::find_named(&sn, want.trim()).map(|i| surfaces[i].clone())
        };
        let ground_name = itf::load_conflicts(&folder)
            .map(|s| s.options.surface)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| nets.iter().map(|n| n.net.surface.clone()).find(|s| !s.trim().is_empty()))
            .or_else(|| pipenet::default_surface(&surfaces));
        let ground = ground_name.as_deref().and_then(pick).map(Ground::new);
        let finish = nets.iter().filter_map(|n| n.net.water.as_ref().map(|w| w.finished.clone())).find(|f| !f.trim().is_empty()).as_deref().and_then(pick).map(Ground::new);
        let mut app = UtilApp {
            project,
            nets,
            alignments,
            align: align_ix,
            fg: None,
            ground,
            finish,
            rules,
            conflicts: Vec::new(),
            problems: Vec::new(),
            selected: None,
            station: 0.0,
            ve: 5.0,
            prof_map: None,
            plan_view: None,
            orbit: Orbit { yaw: 0.6, pitch: 0.7 },
            last_prof: None,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_recheck: None,
            fields: Default::default(),
            fields_for: None,
            status: None,
            pending: None,
            screenshot: shot,
            drive: None,
            close_now: false,
            allow_close: false,
        };
        app.set_alignment(app.align);
        for k in 0..app.nets.len() {
            app.run_rules(k);
        }
        app.full_check();
        if let Some(k) = focus {
            if !app.nets[k].net.pipes.is_empty() {
                app.select(Some(Sel::Pipe(k, 0)));
            }
        }
        Ok(app)
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    pub fn has_screenshot(&self) -> bool {
        self.screenshot.is_some()
    }

    pub fn dirty(&self) -> bool {
        self.nets.iter().any(NetState::dirty)
    }

    pub fn alignment(&self) -> Option<&(String, Alignment)> {
        self.align.map(|i| &self.alignments[i])
    }

    fn set_alignment(&mut self, i: Option<usize>) {
        self.align = i;
        self.fg = None;
        self.prof_map = None;
        if let Some((name, a)) = self.alignment() {
            let fg = self.project.profiles(name).into_iter().find(|p| matches!(p.source, Source::Layout)).and_then(|p| Profile::new(&p.pvis).ok());
            let mid = a.internal_start() + a.length / 2.0;
            self.fg = fg;
            self.station = mid;
        }
    }

    fn views(&self) -> Vec<ViewNet<'_>> {
        self.nets.iter().map(|n| ViewNet { name: &n.name, net: &n.net, results: n.results.as_ref() }).collect()
    }

    /// The profile geometry along the chosen alignment.
    pub fn profile(&self) -> uv::ProfileGeom {
        match self.alignment() {
            Some((name, a)) => uv::profile_geom(a, name, &self.views()),
            None => uv::ProfileGeom::default(),
        }
    }

    /// The existing ground along the alignment.
    pub fn eg_line(&self) -> Vec<[f64; 2]> {
        match (self.alignment(), &self.ground) {
            (Some((_, a)), Some(g)) => uv::profile_ground(a, (a.length / 400.0).max(1.0), &|x, y| g.at(x, y)),
            _ => Vec::new(),
        }
    }

    /// The design profile along the alignment.
    pub fn fg_line(&self) -> Vec<[f64; 2]> {
        let (Some(p), Some((_, a))) = (&self.fg, self.alignment()) else { return Vec::new() };
        let (s0, s1) = (p.start().max(a.internal_start()), p.end().min(a.internal_start() + a.length));
        let n = (((s1 - s0) / 2.0).ceil() as usize).clamp(1, 4000);
        (0..=n).filter_map(|k| {
            let s = s0 + (s1 - s0) * k as f64 / n as f64;
            p.elevation_at(s).map(|z| [s, z])
        })
        .collect()
    }

    /// The pipes cut at the section's station, and their gaps.
    pub fn section(&self) -> (Vec<uv::SectionCut>, Vec<uv::Gap>) {
        let Some((_, a)) = self.alignment() else { return (Vec::new(), Vec::new()) };
        let g = self.ground.as_ref().map(|g| move |x: f64, y: f64| g.at(x, y));
        let cuts = uv::section_cuts(a, self.station, SECTION_HALF, &self.views(), g.as_ref().map(|f| f as &dyn Fn(f64, f64) -> Option<f64>));
        let gaps = uv::neighbour_gaps(&cuts, &self.rules);
        (cuts, gaps)
    }

    /// One cut's label: kind, size, material, invert / crown, cover.
    pub fn cut_label(&self, c: &uv::SectionCut) -> String {
        let n = &self.nets[c.net];
        let p = &n.net.pipes[c.pipe];
        let cover = c.cover.map_or_else(|| "cover —".to_owned(), |v| format!("cover {v:.2}"));
        format!("{} {} {} {} {}\ninv {:.2} / crown {:.2}, {cover}", n.net.kind.label(), n.name, p.id, p.size_label(), p.material, c.invert, c.invert + p.shape.rise())
    }

    // ── Checks ──────────────────────────────────────────────────────────

    fn ground_fn(&self) -> Option<impl Fn(f64, f64) -> Option<f64> + 'static> {
        let g = self.ground?;
        Some(move |x: f64, y: f64| g.at(x, y))
    }

    /// Network `k`'s quick hydraulic rerun and rule findings.
    fn run_rules(&mut self, k: usize) {
        let n = &self.nets[k];
        let mut rules: Vec<(Option<Sel>, String)> = Vec::new();
        let results = if n.net.kind.gravity() {
            match pipecalc::analyse(&n.name, &n.net, "") {
                Ok(r) => Some(r),
                Err(e) => {
                    rules.push((None, format!("{}: not analysed: {e}", n.name)));
                    None
                }
            }
        } else if n.net.water.is_some() {
            match waternet::run(&n.net, &waternet::RunOptions::default()) {
                Ok(w) => Some(waternet::to_net_results(&n.name, &n.net, w, "")),
                Err(e) => {
                    rules.push((None, format!("{}: water run: {e}", n.name)));
                    None
                }
            }
        } else {
            None
        };
        if let Some(r) = &results {
            for v in &r.violations {
                let sel = if v.object == "pipe" { n.net.pipe_index(&v.id).map(|i| Sel::Pipe(k, i)) } else { n.net.struct_index(&v.id).map(|i| Sel::Struct(k, i)) };
                rules.push((sel, format!("{} {} {}: {}", n.name, v.object, v.id, v.text)));
            }
        }
        let n = &mut self.nets[k];
        n.results = results;
        n.rules = rules;
    }

    fn named(&self) -> Vec<(String, PipeNetwork)> {
        self.nets.iter().map(|n| (n.name.clone(), n.net.clone())).collect()
    }

    /// The whole interference check.
    fn full_check(&mut self) {
        let c = {
            let nets = self.named();
            let g = self.ground_fn();
            let a = self.alignment().map(|(_, a)| a);
            let inp = itf::Inputs { rules: &self.rules, ground: g.as_ref().map(|f| f as &dyn Fn(f64, f64) -> Option<f64>), alignment: a };
            itf::check_nets(&nets, &inp, true).0
        };
        self.conflicts = c;
        self.build_problems();
    }

    /// Recheck network `k`'s `pipes` and `structures` only; keep every
    /// other finding.
    fn recheck(&mut self, k: usize, pipes: &[String], structures: &[String]) {
        let name = self.nets[k].name.clone();
        let has = |list: &[String], id: &str| list.iter().any(|x| x.eq_ignore_ascii_case(id));
        let touched = |r: &PartRef| r.network == name && if r.pipe { has(pipes, &r.id) } else { has(structures, &r.id) };
        let kept: Vec<Conflict> = self.conflicts.iter().filter(|c| !(touched(&c.a) || c.b.as_ref().is_some_and(touched))).cloned().collect();
        let found = {
            let nets = self.named();
            let g = self.ground_fn();
            let a = self.alignment().map(|(_, a)| a);
            let inp = itf::Inputs { rules: &self.rules, ground: g.as_ref().map(|f| f as &dyn Fn(f64, f64) -> Option<f64>), alignment: a };
            let focus = |p: &Part| p.net == k && if p.is_pipe() { has(pipes, &p.id) } else { has(structures, &p.id) };
            itf::check_nets_focus(&nets, &inp, true, Some(&focus)).0
        };
        let (n_kept, n_found) = (kept.len(), found.len());
        let mut all: Vec<Conflict> = kept.into_iter().chain(found).collect();
        all.sort_by(|x, y| (x.kind, &x.a.network, &x.a.id).cmp(&(y.kind, &y.a.network, &y.a.id)).then(x.x.total_cmp(&y.x)).then(x.y.total_cmp(&y.y)));
        for (i, c) in all.iter_mut().enumerate() {
            c.id = format!("C{}", i + 1);
        }
        self.conflicts = all;
        self.last_recheck = Some(Recheck { network: name.clone(), pipes: pipes.to_vec(), structures: structures.to_vec(), kept: n_kept, found: n_found, rules_for: vec![name] });
    }

    fn build_problems(&mut self) {
        let mut out = Vec::new();
        for c in &self.conflicts {
            let sel = self.part_sel(&c.a);
            let sta = self.alignment().and_then(|(_, a)| uv::station_offset(a, c.x, c.y)).map(|(s, o)| format!(" sta {} off {o:+.2}", self.station_text(s, 2))).unwrap_or_default();
            out.push(Problem {
                text: format!("{} {} {}: {}{sta}: {} {:.3} m, needs {:.3} m", c.id, c.kind.word(), c.what, c.pipes(), c.direction, c.measured, c.required),
                sel,
                at: Some([c.x, c.y, c.z]),
                kind: Some(c.kind),
            });
        }
        for n in &self.nets {
            for (sel, text) in &n.rules {
                out.push(Problem { text: text.clone(), sel: *sel, at: None, kind: None });
            }
        }
        self.problems = out;
    }

    fn part_sel(&self, r: &PartRef) -> Option<Sel> {
        let k = self.nets.iter().position(|n| n.name == r.network)?;
        let net = &self.nets[k].net;
        if r.pipe { net.pipe_index(&r.id).map(|i| Sel::Pipe(k, i)) } else { net.struct_index(&r.id).map(|i| Sel::Struct(k, i)) }
    }

    pub fn display_station(&self, s: f64) -> f64 {
        self.alignment().map_or(s, |(_, a)| a.internal_to_station(s))
    }

    /// Internal station `s` as every window writes a station (`0+147.34`;
    /// hunt 5: this window alone wrote `147.34`).
    fn station_text(&self, s: f64, decimals: usize) -> String {
        civil_engine::format::format_station(self.display_station(s), decimals)
    }

    // ── Edits ───────────────────────────────────────────────────────────

    /// The pipes and structures that differ between two states of one
    /// network (with each changed pipe's end structures).
    fn diff(before: &PipeNetwork, after: &PipeNetwork) -> (Vec<String>, Vec<String>) {
        let mut pipes = Vec::new();
        let mut structs: Vec<String> = Vec::new();
        let add_s = |id: &str, structs: &mut Vec<String>| {
            if !structs.iter().any(|s| s.eq_ignore_ascii_case(id)) {
                structs.push(id.to_owned());
            }
        };
        for p in &after.pipes {
            let old = before.pipes.iter().find(|q| q.id == p.id);
            if old != Some(p) {
                pipes.push(p.id.clone());
                add_s(&p.from, &mut structs);
                add_s(&p.to, &mut structs);
            }
        }
        for s in &after.structures {
            if before.structures.iter().find(|q| q.id == s.id) != Some(s) {
                add_s(&s.id, &mut structs);
            }
        }
        (pipes, structs)
    }

    /// After network `k` changed from `before`: its rules, the
    /// interference check of what moved, the problems.
    fn changed(&mut self, k: usize, before: &PipeNetwork) {
        let (pipes, structs) = Self::diff(before, &self.nets[k].net);
        self.run_rules(k);
        self.recheck(k, &pipes, &structs);
        self.build_problems();
        self.fields_for = None;
    }

    /// Apply `f` to network `k` as one undo step.
    fn edit(&mut self, k: usize, label: &str, f: impl FnOnce(&mut PipeNetwork) -> Result<(), String>) -> Result<(), String> {
        let before = self.nets[k].net.clone();
        let mut next = before.clone();
        f(&mut next)?;
        next.check()?;
        if next == before {
            return Ok(());
        }
        self.nets[k].net = next;
        self.undo.push(Undo { net: k, before: before.clone(), label: label.to_owned() });
        self.redo.clear();
        self.changed(k, &before);
        self.status = Some((format!("{label}: {}", self.recheck_text()), false));
        Ok(())
    }

    fn recheck_text(&self) -> String {
        let n = self.conflicts.len();
        let r: usize = self.nets.iter().map(|n| n.rules.len()).sum();
        format!("{}, {}", civil_engine::format::plural(n, "conflict"), civil_engine::format::plural(r, "rule finding"))
    }

    /// Show `r`'s error in the status line.
    fn report(&mut self, r: Result<(), String>) {
        if let Err(e) = r {
            self.status = Some((e, true));
        }
    }

    pub fn set_pipe_invert(&mut self, k: usize, i: usize, at_end: bool, z: f64) -> Result<(), String> {
        self.edit(k, "Pipe invert", |net| {
            set_end(net, i, at_end, z);
            Ok(())
        })
    }

    /// Move structure `s`'s lowest invert to `z`: every pipe end there by
    /// the same amount.
    pub fn set_struct_invert(&mut self, k: usize, s: usize, z: f64) -> Result<(), String> {
        self.edit(k, "Structure invert", |net| move_struct_invert(net, s, z))
    }

    pub fn set_rim(&mut self, k: usize, s: usize, z: f64) -> Result<(), String> {
        self.edit(k, "Rim", |net| {
            net.structures[s].rim = z;
            net.structures[s].rim_auto = false;
            Ok(())
        })
    }

    pub fn set_sump(&mut self, k: usize, s: usize, v: f64) -> Result<(), String> {
        if v < 0.0 {
            return Err("Sump: zero or more".into());
        }
        self.edit(k, "Sump", |net| {
            net.structures[s].sump = v;
            Ok(())
        })
    }

    /// The drop across structure `s`: its outlet's invert is set `d` m
    /// under the lowest inlet invert.
    pub fn set_drop(&mut self, k: usize, s: usize, d: f64) -> Result<(), String> {
        self.edit(k, "Drop", |net| {
            let low_in = net.inlets(s).iter().map(|&i| net.pipes[i].inv_end).reduce(f64::min).ok_or("The structure has no pipe coming in")?;
            let out = net.outlet(s).ok_or("The structure has no outlet pipe")?;
            set_end(net, out, false, low_in - d);
            Ok(())
        })
    }

    pub fn set_size(&mut self, k: usize, i: usize, nominal: f64) -> Result<(), String> {
        self.edit(k, "Size", |net| {
            let mut p = net.pipes[i].clone();
            net.size_pipe(&mut p, nominal);
            p.fixed_size = true;
            net.pipes[i] = p;
            Ok(())
        })
    }

    pub fn set_material(&mut self, k: usize, i: usize, name: &str) -> Result<(), String> {
        self.edit(k, "Material", |net| {
            let m = net.parts.material(name).cloned().ok_or_else(|| format!("No material '{name}' in the parts list"))?;
            let mut p = net.pipes[i].clone();
            net.set_material(&mut p, &m);
            net.pipes[i] = p;
            Ok(())
        })
    }

    /// `RD_WATERLOWER` on water pipe `i`: FROM–TO m along it by `dz`
    /// (negative lowers) with `bends`° bends.
    pub fn lower_water(&mut self, k: usize, i: usize, from: f64, to: f64, dz: f64, bends: f64) -> Result<(), String> {
        if self.nets[k].net.kind.gravity() {
            return Err("Lowering is for water pipes; drag a gravity pipe's inverts".into());
        }
        let g = self.ground;
        self.edit(k, "Lower water pipe", move |net| {
            let ground = |x: f64, y: f64| g.and_then(|g| g.at(x, y));
            waternet::lower_pipe(net, i, from, to, Lower::By(dz), bends, &ground).map(|_| ())
        })
    }

    /// Put the pipe's lowering back to the straight line between its ends.
    pub fn straighten_water(&mut self, k: usize, i: usize) -> Result<(), String> {
        self.edit(k, "Straighten water pipe", |net| {
            net.pipes[i].profile.clear();
            Ok(())
        })
    }

    pub fn undo(&mut self) {
        let Some(u) = self.undo.pop() else { return };
        let now = std::mem::replace(&mut self.nets[u.net].net, u.before);
        self.redo.push(Undo { net: u.net, before: now.clone(), label: u.label.clone() });
        self.changed(u.net, &now);
        self.status = Some((format!("Undone: {}", u.label), false));
    }

    pub fn redo(&mut self) {
        let Some(u) = self.redo.pop() else { return };
        let now = std::mem::replace(&mut self.nets[u.net].net, u.before);
        self.undo.push(Undo { net: u.net, before: now.clone(), label: u.label.clone() });
        self.changed(u.net, &now);
        self.status = Some((format!("Redone: {}", u.label), false));
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    // ── Drags ───────────────────────────────────────────────────────────

    /// The grips of the profile and where they are (station, elevation).
    pub fn grips(&self, g: &uv::ProfileGeom) -> Vec<(Grip, f64, f64)> {
        let mut out = Vec::new();
        for s in &g.structures {
            if let Some(inv) = s.invert {
                out.push((Grip::Invert(s.net, s.structure), s.station, inv));
            }
            if !s.water {
                out.push((Grip::Rim(s.net, s.structure), s.station, s.rim));
            }
        }
        for p in &g.along {
            if !self.nets[p.net].net.kind.gravity() {
                continue;
            }
            let (a, b) = (p.pts[0], p.pts[p.pts.len() - 1]);
            out.push((Grip::PipeEnd { net: p.net, pipe: p.pipe, end: false }, a[0], a[1]));
            out.push((Grip::PipeEnd { net: p.net, pipe: p.pipe, end: true }, b[0], b[1]));
        }
        out
    }

    /// The grip nearest screen point `at` on map `m`, within the pick
    /// distance; pipe ends first (they sit on the structure's invert).
    pub fn grip_at(&self, m: &ProfMap, at: Pos2) -> Option<Grip> {
        let g = self.profile();
        let mut best: Option<(f32, Grip)> = None;
        for (grip, s, z) in self.grips(&g) {
            let d = m.p(s, z).distance(at);
            // A pipe end wins a tie with the structure invert under it.
            let d = if matches!(grip, Grip::PipeEnd { .. }) { d - 0.5 } else { d };
            if d <= GRIP_PX && best.is_none_or(|b| d < b.0) {
                best = Some((d, grip));
            }
        }
        best.map(|b| b.1)
    }

    pub fn begin_drag(&mut self, grip: Grip) {
        let k = match grip {
            Grip::Invert(k, _) | Grip::Rim(k, _) | Grip::PipeEnd { net: k, .. } => k,
        };
        self.drag = Some(Drag { grip, before: self.nets[k].net.clone() });
        self.select(Some(match grip {
            Grip::Invert(k, s) | Grip::Rim(k, s) => Sel::Struct(k, s),
            Grip::PipeEnd { net, pipe, .. } => Sel::Pipe(net, pipe),
        }));
    }

    /// Move the dragged grip to elevation `z` (live: the rules and the
    /// interference check of what moved run again).
    pub fn drag_to(&mut self, z: f64) {
        let Some(d) = &self.drag else { return };
        let grip = d.grip;
        let k = match grip {
            Grip::Invert(k, _) | Grip::Rim(k, _) | Grip::PipeEnd { net: k, .. } => k,
        };
        let before = self.nets[k].net.clone();
        let mut net = before.clone();
        let r = match grip {
            Grip::Invert(_, s) => move_struct_invert(&mut net, s, z),
            Grip::Rim(_, s) => {
                net.structures[s].rim = z;
                net.structures[s].rim_auto = false;
                Ok(())
            }
            Grip::PipeEnd { pipe, end, .. } => {
                set_end(&mut net, pipe, end, z);
                Ok(())
            }
        };
        if r.is_ok() && net != before {
            self.nets[k].net = net;
            self.changed(k, &before);
        }
    }

    pub fn end_drag(&mut self) {
        let Some(d) = self.drag.take() else { return };
        let k = match d.grip {
            Grip::Invert(k, _) | Grip::Rim(k, _) | Grip::PipeEnd { net: k, .. } => k,
        };
        if self.nets[k].net != d.before {
            self.undo.push(Undo { net: k, before: d.before, label: "Drag".into() });
            self.redo.clear();
            self.status = Some((format!("Dragged: {}", self.recheck_text()), false));
        }
    }

    // ── Selection ───────────────────────────────────────────────────────

    pub fn select(&mut self, s: Option<Sel>) {
        self.selected = s;
        self.fields_for = None;
    }

    /// Zoom to problem `i`: select its part, take its station, centre the
    /// plan on it.
    pub fn zoom_to(&mut self, i: usize) {
        let Some(p) = self.problems.get(i).cloned() else { return };
        if p.sel.is_some() {
            self.select(p.sel);
        }
        let at = p.at.or_else(|| p.sel.and_then(|s| self.sel_point(s)).map(|(x, y)| [x, y, 0.0]));
        if let Some([x, y, _]) = at {
            if let Some((s, _)) = self.alignment().and_then(|(_, a)| uv::station_offset(a, x, y)) {
                self.station = s;
            }
            if let Some(v) = &mut self.plan_view {
                v.cx = x;
                v.cy = y;
                v.k = v.k.max(4.0);
            }
        }
    }

    fn sel_point(&self, s: Sel) -> Option<(f64, f64)> {
        match s {
            Sel::Struct(k, i) => self.nets[k].net.structures.get(i).map(|s| (s.x, s.y)),
            Sel::Pipe(k, i) => self.nets[k].net.pipe_points(i).map(|(a, b)| ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0)),
        }
    }

    /// The part nearest plan point (x, y) within `tol` m.
    pub fn plan_pick(&self, x: f64, y: f64, tol: f64) -> Option<Sel> {
        let mut best: Option<(f64, Sel)> = None;
        for (k, n) in self.nets.iter().enumerate() {
            for (i, s) in n.net.structures.iter().enumerate() {
                let d = (s.x - x).hypot(s.y - y) - s.outside() / 2.0;
                if d <= tol && best.is_none_or(|b| d < b.0) {
                    best = Some((d - 1e-6, Sel::Struct(k, i)));
                }
            }
            for i in 0..n.net.pipes.len() {
                let Some((a, b)) = n.net.pipe_points(i) else { continue };
                let d = seg_dist([x, y], a, b) - n.net.pipes[i].outside_span() / 2.0;
                if d <= tol && best.is_none_or(|bb| d < bb.0) {
                    best = Some((d, Sel::Pipe(k, i)));
                }
            }
        }
        best.map(|b| b.1)
    }

    // ── Save ────────────────────────────────────────────────────────────

    /// Write the changed networks as one version-history save.
    pub fn save(&mut self) -> Result<String, String> {
        let changed: Vec<usize> = (0..self.nets.len()).filter(|&k| self.nets[k].dirty()).collect();
        if changed.is_empty() {
            return Ok("Nothing to save".into());
        }
        let nets: Vec<(String, PipeNetwork)> = changed.iter().map(|&k| (self.nets[k].name.clone(), self.nets[k].net.clone())).collect();
        let mut views: Vec<String> = Vec::new();
        for (_, net) in &nets {
            let own = (!net.alignment.trim().is_empty()).then(|| net.alignment.clone());
            for a in own.into_iter().chain(uv::crossed_alignments(&self.alignments, net)) {
                if !views.iter().any(|v| v.eq_ignore_ascii_case(&a)) {
                    views.push(a);
                }
            }
        }
        let rec = history::apply_networks(&self.project, &nets, &views, "Utilities designer")?;
        for &k in &changed {
            self.nets[k].saved = self.nets[k].net.clone();
        }
        let names: Vec<&str> = nets.iter().map(|(n, _)| n.as_str()).collect();
        Ok(format!("Saved {} (history {}); OCS redraws them", names.join(", "), rec.save.id))
    }

    fn do_save(&mut self) {
        self.status = Some(match self.save() {
            Ok(m) => (m, false),
            Err(e) => (e, true),
        });
    }

    /// Drop every unsaved change.
    pub fn discard(&mut self) {
        for k in 0..self.nets.len() {
            if self.nets[k].dirty() {
                self.nets[k].net = self.nets[k].saved.clone();
                self.run_rules(k);
            }
        }
        self.undo.clear();
        self.redo.clear();
        self.full_check();
        self.fields_for = None;
        self.status = Some(("Changes discarded".into(), false));
    }

    pub fn state_line(&self) -> String {
        let sel = match self.selected {
            Some(Sel::Pipe(k, i)) => format!("pipe {}/{}", self.nets[k].name, self.nets[k].net.pipes[i].id),
            Some(Sel::Struct(k, i)) => format!("structure {}/{}", self.nets[k].name, self.nets[k].net.structures[i].id),
            None => "nothing".into(),
        };
        format!(
            "utilities: {}, alignment {}, station {:.2}, selected {sel}, {}, {}, dirty {}, undo {}",
            civil_engine::format::plural(self.nets.len(), "network"),
            self.alignment().map_or("none", |(n, _)| n.as_str()),
            self.display_station(self.station),
            civil_engine::format::plural(self.conflicts.len(), "conflict"),
            civil_engine::format::plural(self.problems.len(), "problem"),
            self.dirty(),
            self.undo.len()
        )
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("util-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::left("util-side")
            .resizable(true)
            .default_size(330.0)
            .size_range(260.0..=520.0)
            .frame(theme::side_frame())
            .show(ui, |ui| self.side(ui));
        egui::CentralPanel::default().frame(theme::canvas_frame().inner_margin(egui::Margin::same(theme::space::XS as i8))).show(ui, |ui| self.canvases(ui));
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::UTILITIES);
            ui.separator();
            let names: Vec<String> = self.alignments.iter().map(|(n, _)| n.clone()).collect();
            let shown = self.alignment().map_or("no alignment".to_owned(), |(n, _)| n.clone());
            let mut pick = None;
            let combo = egui::ComboBox::from_id_salt("util-align").selected_text(&shown).show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if ui.selectable_label(self.align == Some(i), n).named(&format!("Alignment: {n}")).clicked() {
                        pick = Some(i);
                    }
                }
            });
            control::seen_value(combo.response, "Alignment", Kind::Button, || shown.clone());
            if let Some(i) = pick {
                self.set_alignment(Some(i));
                self.full_check();
            }
            ui.separator();
            if ui.add_enabled(self.can_undo(), egui::Button::new("Undo")).named("Undo").clicked() {
                self.undo();
            }
            if ui.add_enabled(self.can_redo(), egui::Button::new("Redo")).named("Redo").clicked() {
                self.redo();
            }
            let dirty = self.dirty();
            if ui.add_enabled(dirty, ui_kit::save_button("Save", dirty)).named("Save").on_hover_text("Save the networks (Ctrl+S)").on_disabled_hover_text("No unsaved changes").clicked() {
                self.do_save();
            }
            if ui.add_enabled(dirty, egui::Button::new("Discard Edits")).named("Discard Edits").named("Discard").on_hover_text("Put back what was opened or last saved").on_disabled_hover_text("No edits to discard").clicked() {
                self.discard();
            }
            if ui.button("Close").named("Close").clicked() {
                if self.dirty() {
                    self.pending = Some(Pending::Close);
                } else {
                    self.allow_close = true;
                    self.close_now = true;
                }
            }
            ui.separator();
            ui.label("VE");
            let r = ui.add(egui::DragValue::new(&mut self.ve).range(1.0..=50.0).speed(0.2));
            control::seen_value(r.clone(), "Vertical exaggeration", Kind::Field, || format!("{}", self.ve));
            if r.changed() {
                self.prof_map = None;
            }
            if ui.button("Fit").named("Fit").clicked() {
                self.prof_map = None;
                self.plan_view = None;
            }
            if let Some((msg, err)) = &self.status {
                ui.separator();
                ui_kit::status(ui, msg.as_str(), ui_kit::Tone::of_error(*err));
            }
        });
        if self.pending.is_some() {
            ui.add_space(theme::space::XS);
            ui_kit::notice(ui, ui_kit::Tone::Warning, |ui| {
                ui.label(RichText::new("The networks have unsaved changes.").color(theme::WARNING));
                if ui.add(ui_kit::primary_button("Save and close")).named("Unsaved: Save").clicked() {
                    self.do_save();
                    if !self.dirty() {
                        self.allow_close = true;
                        self.close_now = true;
                    }
                }
                if ui.button("Discard").named("Unsaved: Discard").clicked() {
                    self.discard();
                    self.allow_close = true;
                    self.close_now = true;
                }
                if ui.button("Cancel").named("Unsaved: Cancel").clicked() {
                    self.pending = None;
                }
            });
        }
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Networks"));
        let mut pick = None;
        for (k, n) in self.nets.iter().enumerate() {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, kind_color(n.net.kind));
                let on = matches!(self.selected, Some(Sel::Pipe(j, _)) | Some(Sel::Struct(j, _)) if j == k);
                let text = format!("{} ({}, {}){}", n.name, n.net.kind.label(), civil_engine::format::plural(n.net.pipes.len(), "pipe"), if n.dirty() { " *" } else { "" });
                if ui.selectable_label(on, text).named(&format!("Network: {}", n.name)).clicked() && !n.net.pipes.is_empty() {
                    pick = Some(Sel::Pipe(k, 0));
                }
            });
        }
        if pick.is_some() {
            self.select(pick);
        }
        ui.separator();
        self.properties(ui);
        ui.separator();
        ui.label(RichText::new(format!("Problems ({})", self.problems.len())).strong());
        let mut zoom = None;
        egui::ScrollArea::vertical().id_salt("util-problems").auto_shrink([false, false]).show(ui, |ui| {
            for (i, p) in self.problems.iter().enumerate() {
                let c = p.kind.map_or(theme::WARNING, conflict_color);
                let r = ui.add(egui::Button::new(RichText::new(&p.text).color(c).size(theme::font::TINY)).wrap()).named(&format!("Problem {}", i + 1));
                if r.clicked() {
                    zoom = Some(i);
                }
            }
        });
        if let Some(i) = zoom {
            self.zoom_to(i);
        }
    }

    /// The typed field `key` with its current `value`; Enter (or leaving
    /// it) hands back the parsed number when it changed.
    fn num_field(ui: &mut egui::Ui, fields: &mut std::collections::BTreeMap<&'static str, String>, key: &'static str, label: &str, value: f64) -> Option<f64> {
        let mut out = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).color(theme::TEXT_DIM));
            let text = fields.entry(key).or_insert_with(|| format!("{value:.3}"));
            let r = ui.add(egui::TextEdit::singleline(text).desired_width(90.0));
            let r = control::seen_value(r, label, Kind::Field, || text.clone());
            if r.lost_focus() {
                match num(text) {
                    Some(v) if (v - value).abs() > 1e-9 => out = Some(v),
                    Some(_) => {}
                    None => *text = format!("{value:.3}"),
                }
            }
        });
        out
    }

    fn properties(&mut self, ui: &mut egui::Ui) {
        if self.fields_for != self.selected {
            self.fields.clear();
            self.fields_for = self.selected;
        }
        let Some(sel) = self.selected else {
            ui.label(RichText::new("Click a pipe or structure (plan or profile) to edit it.").color(theme::TEXT_DIM));
            return;
        };
        let mut fields = std::mem::take(&mut self.fields);
        let mut result: Option<Result<(), String>> = None;
        match sel {
            Sel::Pipe(k, i) => {
                let n = &self.nets[k];
                let p = n.net.pipes[i].clone();
                let gravity = n.net.kind.gravity();
                ui.label(RichText::new(format!("Pipe {} of {} ({} to {})", p.id, n.name, p.from, p.to)).strong());
                let slope = n.net.slope(i) * 100.0;
                let len = n.net.length(i);
                ui.label(RichText::new(format!("{} {}, OD {:.0} mm, length {len:.2} m{}", p.size_label(), p.material, p.outside_rise() * 1000.0, if gravity { format!(", slope {slope:.3} %") } else { String::new() })).color(theme::TEXT_DIM));
                // Size from the catalog list of its material.
                let steps = n.net.parts.steps(&p.material, 0.0);
                let shown = p.size_label();
                let mut size_pick = None;
                let combo = egui::ComboBox::from_id_salt("util-size").selected_text(&shown).show_ui(ui, |ui| {
                    for (nom, _, _) in &steps {
                        let label = format!("{:.0} mm", nom * 1000.0);
                        if ui.selectable_label((p.nominal_size() - nom).abs() < 5e-4, &label).named(&format!("Size: {label}")).clicked() {
                            size_pick = Some(*nom);
                        }
                    }
                });
                control::seen_value(combo.response, "Size", Kind::Button, || shown.clone());
                let mats: Vec<String> = n.net.parts.materials.iter().filter(|m| m.kinds.is_empty() || m.kinds.contains(&n.net.kind)).map(|m| m.name.clone()).collect();
                let mut mat_pick = None;
                let combo = egui::ComboBox::from_id_salt("util-mat").selected_text(&p.material).show_ui(ui, |ui| {
                    for m in &mats {
                        if ui.selectable_label(m.eq_ignore_ascii_case(&p.material), m).named(&format!("Material: {m}")).clicked() {
                            mat_pick = Some(m.clone());
                        }
                    }
                });
                control::seen_value(combo.response, "Material", Kind::Button, || p.material.clone());
                if let Some(v) = size_pick {
                    result = Some(self.set_size(k, i, v));
                } else if let Some(m) = mat_pick {
                    result = Some(self.set_material(k, i, &m));
                } else if let Some(v) = Self::num_field(ui, &mut fields, "inv0", "Invert start", p.inv_start) {
                    result = Some(self.set_pipe_invert(k, i, false, v));
                } else if let Some(v) = Self::num_field(ui, &mut fields, "inv1", "Invert end", p.inv_end) {
                    result = Some(self.set_pipe_invert(k, i, true, v));
                }
                if !gravity {
                    ui.label(RichText::new(format!("Lowered range ({})", crate::ocs_path::LOWER_WATER_PIPE.label())).color(theme::TEXT_DIM));
                    for (key, label, def) in [("from", "From (m along)", len * 0.4), ("to", "To (m along)", len * 0.6), ("dz", "DZ (m, − lowers)", -0.5), ("bends", "Bends (°)", 45.0)] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(label).color(theme::TEXT_DIM));
                            let t = fields.entry(key).or_insert_with(|| format!("{def:.2}"));
                            let r = ui.add(egui::TextEdit::singleline(t).desired_width(70.0));
                            control::seen_value(r, label, Kind::Field, || t.clone());
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Lower").named("Lower").clicked() {
                            let g = |key: &str| fields.get(key).and_then(|t| num(t));
                            result = Some(match (g("from"), g("to"), g("dz"), g("bends")) {
                                (Some(f), Some(t), Some(d), Some(b)) => self.lower_water(k, i, f, t, d, b),
                                _ => Err("From, To, DZ and Bends need numbers".into()),
                            });
                        }
                        if ui.add_enabled(!p.profile.is_empty(), egui::Button::new("Straighten")).named("Straighten").clicked() {
                            result = Some(self.straighten_water(k, i));
                        }
                    });
                }
            }
            Sel::Struct(k, s) => {
                let n = &self.nets[k];
                let st = n.net.structures[s].clone();
                ui.label(RichText::new(format!("Structure {} of {} ({})", st.id, n.name, st.kind.label())).strong());
                let low = n.net.lowest_invert(s);
                let drop = match (n.net.inlets(s).iter().map(|&i| n.net.pipes[i].inv_end).reduce(f64::min), n.net.outlet(s)) {
                    (Some(li), Some(o)) => Some(li - n.net.pipes[o].inv_start),
                    _ => None,
                };
                ui.label(RichText::new(format!("Ø {:.2} m, depth {}", st.diameter, low.map_or("—".into(), |l| format!("{:.2}", st.rim - l + st.sump)))).color(theme::TEXT_DIM));
                if let Some(v) = Self::num_field(ui, &mut fields, "rim", "Rim", st.rim) {
                    result = Some(self.set_rim(k, s, v));
                } else if let Some(v) = Self::num_field(ui, &mut fields, "sump", "Sump", st.sump) {
                    result = Some(self.set_sump(k, s, v));
                }
                if let Some(l) = low {
                    if let Some(v) = Self::num_field(ui, &mut fields, "inv", "Invert", l) {
                        result = Some(self.set_struct_invert(k, s, v));
                    }
                }
                if let Some(d) = drop {
                    if let Some(v) = Self::num_field(ui, &mut fields, "drop", "Drop", d) {
                        result = Some(self.set_drop(k, s, v));
                    }
                }
            }
        }
        if result.is_none() {
            self.fields = fields;
        }
        if let Some(r) = result {
            self.report(r);
            self.fields_for = None;
        }
    }

    fn canvases(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let mid_y = full.top() + full.height() * 0.45;
        let mid_x = full.left() + full.width() * 0.62;
        let gap = 4.0;
        let plan = Rect::from_min_max(full.min, Pos2::new(mid_x - gap, mid_y - gap));
        let three = Rect::from_min_max(Pos2::new(mid_x + gap, full.top()), Pos2::new(full.right(), mid_y - gap));
        let prof = Rect::from_min_max(Pos2::new(full.left(), mid_y + gap), Pos2::new(mid_x - gap, full.bottom()));
        let sect = Rect::from_min_max(Pos2::new(mid_x + gap, mid_y + gap), full.max);
        self.plan_pane(ui, plan);
        self.three_pane(ui, three);
        self.profile_pane(ui, prof);
        self.section_pane(ui, sect);
        ui.allocate_rect(full, Sense::hover());
    }

    fn pane_frame(ui: &egui::Ui, r: Rect, title: &str) -> egui::Painter {
        let painter = ui.painter_at(r);
        painter.rect_filled(r, 2.0, theme::PANEL);
        painter.text(r.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(theme::font::SMALL), theme::TEXT_DIM);
        painter
    }

    fn plan_extents(&self) -> Option<(f64, f64, f64, f64)> {
        let mut e: Option<(f64, f64, f64, f64)> = None;
        let mut add = |x: f64, y: f64| {
            e = Some(match e {
                None => (x, x, y, y),
                Some((a, b, c, d)) => (a.min(x), b.max(x), c.min(y), d.max(y)),
            })
        };
        for n in &self.nets {
            for s in &n.net.structures {
                add(s.x, s.y);
            }
        }
        if let Some((_, a)) = self.alignment() {
            for p in align_stroke(a) {
                add(p.e, p.n);
            }
        }
        e
    }

    fn plan_pane(&mut self, ui: &mut egui::Ui, r: Rect) {
        let painter = Self::pane_frame(ui, r, "Plan");
        let resp = ui.interact(r, egui::Id::new("util-plan"), Sense::click_and_drag());
        let resp = control::seen(resp, "Plan", Kind::Canvas);
        if self.plan_view.is_none() {
            if let Some((x0, x1, y0, y1)) = self.plan_extents() {
                let k = ((r.width() as f64 * 0.9) / (x1 - x0).max(1.0)).min((r.height() as f64 * 0.9) / (y1 - y0).max(1.0));
                self.plan_view = Some(PlanView { cx: (x0 + x1) / 2.0, cy: (y0 + y1) / 2.0, k });
            }
        }
        let Some(mut v) = self.plan_view else { return };
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if scroll != 0.0 {
                v.k *= (1.0 + scroll as f64 / 400.0).clamp(0.5, 2.0);
            }
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            let d = resp.drag_delta();
            v.cx -= d.x as f64 / v.k;
            v.cy += d.y as f64 / v.k;
        }
        self.plan_view = Some(v);
        let c = r.center();
        let p = |x: f64, y: f64| Pos2::new(c.x + ((x - v.cx) * v.k) as f32, c.y - ((y - v.cy) * v.k) as f32);
        let inv = |q: Pos2| (v.cx + (q.x - c.x) as f64 / v.k, v.cy - (q.y - c.y) as f64 / v.k);
        if let Some((_, a)) = self.alignment() {
            let pts: Vec<Pos2> = align_stroke(a).iter().map(|q| p(q.e, q.n)).collect();
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, theme::PROFILE_DESIGN)));
            if let Some((l, rr)) = uv::cut_line(a, self.station, SECTION_HALF) {
                painter.extend(egui::Shape::dashed_line(&[p(l[0], l[1]), p(rr[0], rr[1])], Stroke::new(1.0, theme::WARNING), 6.0, 4.0));
            }
        }
        for (k, n) in self.nets.iter().enumerate() {
            let col = kind_color(n.net.kind);
            for i in 0..n.net.pipes.len() {
                let Some((a, b)) = n.net.pipe_points(i) else { continue };
                let w = ((n.net.pipes[i].outside_span() * v.k) as f32).max(1.5);
                let sel = self.selected == Some(Sel::Pipe(k, i));
                painter.line_segment([p(a[0], a[1]), p(b[0], b[1])], Stroke::new(w, if sel { theme::SELECTED } else { col.gamma_multiply(0.75) }));
                painter.line_segment([p(a[0], a[1]), p(b[0], b[1])], Stroke::new(1.0, col));
            }
            for (i, s) in n.net.structures.iter().enumerate() {
                let rad = ((s.outside().max(0.5) / 2.0 * v.k) as f32).max(3.0);
                let sel = self.selected == Some(Sel::Struct(k, i));
                painter.circle_stroke(p(s.x, s.y), rad, Stroke::new(if sel { 2.5 } else { 1.2 }, if sel { theme::SELECTED } else { col }));
            }
        }
        for cf in &self.conflicts {
            painter.circle_stroke(p(cf.x, cf.y), 9.0, Stroke::new(2.0, conflict_color(cf.kind)));
            painter.text(p(cf.x, cf.y) + egui::vec2(10.0, -10.0), egui::Align2::LEFT_BOTTOM, &cf.id, egui::FontId::proportional(10.0), conflict_color(cf.kind));
        }
        if resp.clicked() {
            if let Some(q) = resp.interact_pointer_pos() {
                let (x, y) = inv(q);
                let tol = GRIP_PX as f64 / v.k;
                let pick = self.plan_pick(x, y, tol);
                self.select(pick);
                if let Some((s, _)) = self.alignment().and_then(|(_, a)| uv::station_offset(a, x, y)) {
                    self.station = s;
                }
            }
        }
    }

    fn three_pane(&mut self, ui: &mut egui::Ui, r: Rect) {
        let painter = Self::pane_frame(ui, r, "3D (drag to orbit)");
        let resp = ui.interact(r, egui::Id::new("util-3d"), Sense::click_and_drag());
        let resp = control::seen(resp, "3D", Kind::Canvas);
        if resp.dragged() {
            let d = resp.drag_delta();
            self.orbit.yaw += d.x as f64 * 0.01;
            self.orbit.pitch = (self.orbit.pitch + d.y as f64 * 0.01).clamp(0.05, 1.5);
        }
        let Some((x0, x1, y0, y1)) = self.plan_extents() else { return };
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let mut zs: Vec<f64> = self.nets.iter().flat_map(|n| n.net.structures.iter().map(|s| s.rim)).collect();
        zs.sort_by(f64::total_cmp);
        let cz = zs.get(zs.len() / 2).copied().unwrap_or(0.0);
        let span = (x1 - x0).max(y1 - y0).max(1.0);
        let k = (r.width().min(r.height()) as f64 * 0.8) / span;
        let (cyaw, syaw, cp, sp) = (self.orbit.yaw.cos(), self.orbit.yaw.sin(), self.orbit.pitch.cos(), self.orbit.pitch.sin());
        let ve = 3.0;
        let c = r.center();
        let p3 = |x: f64, y: f64, z: f64| {
            let (dx, dy, dz) = (x - cx, y - cy, (z - cz) * ve);
            let u = dx * cyaw - dy * syaw;
            let w = dx * syaw + dy * cyaw;
            Pos2::new(c.x + (u * k) as f32, c.y - ((dz * cp + w * sp) * k) as f32)
        };
        for (k_net, n) in self.nets.iter().enumerate() {
            let col = kind_color(n.net.kind);
            for i in 0..n.net.pipes.len() {
                let half = n.net.pipes[i].shape.rise() / 2.0;
                let pts: Vec<Pos2> = n.net.profile_points(i).iter().filter_map(|q| waternet::point_along(&n.net, i, q[0]).map(|xy| p3(xy[0], xy[1], q[1] + half))).collect();
                let sel = self.selected == Some(Sel::Pipe(k_net, i));
                painter.add(egui::Shape::line(pts, Stroke::new(if sel { 2.5 } else { 1.2 }, if sel { theme::SELECTED } else { col })));
            }
            for (i, s) in n.net.structures.iter().enumerate() {
                let rr = s.outside() / 2.0;
                if rr <= 0.0 || s.kind.is_end() {
                    continue;
                }
                let z0 = n.net.bottom(i).unwrap_or(s.rim - 1.0);
                let ring = |z: f64| -> Vec<Pos2> { (0..=16).map(|t| t as f64 * std::f64::consts::TAU / 16.0).map(|t| p3(s.x + rr * t.cos(), s.y + rr * t.sin(), z)).collect() };
                let st = Stroke::new(1.0, col.gamma_multiply(0.8));
                painter.add(egui::Shape::line(ring(z0), st));
                painter.add(egui::Shape::line(ring(s.rim), st));
                for t in 0..4 {
                    let a = t as f64 * std::f64::consts::FRAC_PI_2;
                    painter.line_segment([p3(s.x + rr * a.cos(), s.y + rr * a.sin(), z0), p3(s.x + rr * a.cos(), s.y + rr * a.sin(), s.rim)], st);
                }
            }
        }
        for cf in &self.conflicts {
            painter.circle_filled(p3(cf.x, cf.y, cf.z), 4.0, conflict_color(cf.kind));
        }
    }

    /// The profile's map for `r`: the stored one, or a fit of the
    /// alignment and the networks.
    fn prof_map_for(&mut self, r: Rect, g: &uv::ProfileGeom, eg: &[[f64; 2]], fg: &[[f64; 2]]) -> Option<ProfMap> {
        if let Some(m) = self.prof_map.filter(|m| m.rect == r && (m.ve - self.ve).abs() < 1e-12) {
            return Some(m);
        }
        let (_, a) = self.alignment()?;
        let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
        let mut z: Option<(f64, f64)> = g.extents().map(|e| (e.2, e.3));
        for q in eg.iter().chain(fg) {
            z = Some(z.map_or((q[1], q[1]), |(lo, hi)| (lo.min(q[1]), hi.max(q[1]))));
        }
        let (z0, z1) = z.unwrap_or((0.0, 10.0));
        let m = ProfMap::fit(r.shrink2(egui::vec2(36.0, 18.0)), (s0, s1, z0, z1), self.ve);
        let m = ProfMap { rect: m.rect, ..m };
        self.prof_map = Some(m);
        Some(m)
    }

    fn profile_pane(&mut self, ui: &mut egui::Ui, r: Rect) {
        let ground = self.ground.map_or("no ground".to_owned(), |g| format!("ground {}", g.name()));
        let painter = Self::pane_frame(ui, r, &format!("Profile (VE {:.1}×, {ground})", self.ve));
        let resp = ui.interact(r, egui::Id::new("util-profile"), Sense::click_and_drag());
        let resp = control::seen(resp, "Profile", Kind::Canvas);
        let g = self.profile();
        let (eg, fg) = (self.eg_line(), self.fg_line());
        let Some(mut m) = self.prof_map_for(r, &g, &eg, &fg) else {
            painter.text(r.center(), egui::Align2::CENTER_CENTER, "No alignment", egui::FontId::proportional(theme::font::LABEL), theme::TEXT_DIM);
            return;
        };
        // Zoom and pan (the map stays put while a grip is dragged).
        if resp.hovered() && self.drag.is_none() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if scroll != 0.0 {
                if let Some(at) = resp.hover_pos() {
                    m.zoom((1.0 + scroll as f64 / 400.0).clamp(0.5, 2.0), at);
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            m.pan(resp.drag_delta());
        }
        self.prof_map = Some(m);
        self.last_prof = Some(m);
        // Grip drags.
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(at) = ui.input(|i| i.pointer.press_origin()) {
                if let Some(grip) = self.grip_at(&m, at) {
                    self.begin_drag(grip);
                }
            }
        }
        if self.drag.is_some() && resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(at) = resp.interact_pointer_pos() {
                self.drag_to((m.z_at(at.y) * 1000.0).round() / 1000.0);
            }
        }
        if resp.drag_stopped() {
            self.end_drag();
        }
        if resp.clicked() {
            if let Some(at) = resp.interact_pointer_pos() {
                match self.grip_at(&m, at) {
                    Some(Grip::Invert(k, s)) | Some(Grip::Rim(k, s)) => self.select(Some(Sel::Struct(k, s))),
                    Some(Grip::PipeEnd { net, pipe, .. }) => self.select(Some(Sel::Pipe(net, pipe))),
                    None => self.station = m.s_at(at.x),
                }
            }
        }
        let g = self.profile();
        let clip = painter.with_clip_rect(m.rect.expand(16.0));
        let line = |pts: &[[f64; 2]], st: Stroke| {
            clip.add(egui::Shape::line(pts.iter().map(|q| m.p(q[0], q[1])).collect(), st));
        };
        line(&eg, Stroke::new(1.5, theme::PROFILE_GROUND));
        line(&fg, Stroke::new(1.5, theme::PROFILE_DESIGN));
        // The section's station.
        clip.extend(egui::Shape::dashed_line(&[Pos2::new(m.p(self.station, 0.0).x, m.rect.top()), Pos2::new(m.p(self.station, 0.0).x, m.rect.bottom())], Stroke::new(1.0, theme::WARNING), 5.0, 4.0));
        let sel_kind = match self.selected {
            Some(Sel::Pipe(k, _)) => Some((k, self.nets[k].net.kind)),
            _ => None,
        };
        let font = egui::FontId::proportional(10.0);
        for s in &g.structures {
            let col = kind_color(self.nets[s.net].net.kind);
            let sel = self.selected == Some(Sel::Struct(s.net, s.structure));
            let st = Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { theme::SELECTED } else { col });
            if s.water {
                clip.rect_stroke(Rect::from_center_size(m.p(s.station, s.bottom), egui::vec2(7.0, 7.0)), 0.0, st, egui::StrokeKind::Middle);
                continue;
            }
            let a = m.p(s.station - s.half_width, s.bottom);
            let b = m.p(s.station + s.half_width, s.rim);
            clip.rect_stroke(Rect::from_two_pos(a, b), 0.0, st, egui::StrokeKind::Middle);
            clip.text(m.p(s.station, s.rim) - egui::vec2(0.0, 3.0), egui::Align2::CENTER_BOTTOM, &self.nets[s.net].net.structures[s.structure].id, font.clone(), col);
        }
        for p in &g.along {
            let col = kind_color(p.kind);
            let sel = self.selected == Some(Sel::Pipe(p.net, p.pipe));
            let c = if sel { theme::SELECTED } else { col };
            let run = |dz: f64| p.pts.iter().map(|q| [q[0], q[1] + dz]).collect::<Vec<_>>();
            line(&run(0.0), Stroke::new(1.2, c));
            line(&run(p.rise), Stroke::new(1.2, c));
            if p.wall > 0.0 {
                line(&run(-p.wall), Stroke::new(0.8, c.gamma_multiply(0.7)));
                line(&run(p.rise + p.wall), Stroke::new(0.8, c.gamma_multiply(0.7)));
            }
            if let Some(h) = p.hgl {
                clip.add(egui::Shape::line(vec![m.p(h[0][0], h[0][1]), m.p(h[1][0], h[1][1])], Stroke::new(1.0, theme::UTIL_HGL)));
            }
            if let Some((sk, kind)) = sel_kind {
                if sk != p.net || sel {
                    let clr = self.envelope(kind, p.kind, sel);
                    for dz in [-p.wall - clr, p.rise + p.wall + clr] {
                        let pts: Vec<Pos2> = run(dz).iter().map(|q| m.p(q[0], q[1])).collect();
                        clip.extend(egui::Shape::dashed_line(&pts, Stroke::new(0.8, c.gamma_multiply(0.8)), 4.0, 3.0));
                    }
                }
            }
        }
        for e in &g.crossings {
            let col = kind_color(e.kind);
            let sel = self.selected == Some(Sel::Pipe(e.net, e.pipe));
            let c = if sel { theme::SELECTED } else { col };
            let centre = m.p(e.station, e.zc);
            let ell = |hw: f64, hh: f64| -> Vec<Pos2> {
                let (a, b) = m.half(hw, hh);
                (0..=40).map(|t| t as f32 * std::f32::consts::TAU / 40.0).map(|t| centre + egui::vec2(a * t.cos(), b * t.sin())).collect()
            };
            clip.add(egui::Shape::line(ell(e.half_w, e.half_h), Stroke::new(1.5, c)));
            clip.add(egui::Shape::line(ell(e.in_half_w, e.in_half_h), Stroke::new(0.8, c.gamma_multiply(0.7))));
            if let Some((sk, kind)) = sel_kind {
                if sk != e.net || sel {
                    let clr = self.envelope(kind, e.kind, sel);
                    clip.extend(egui::Shape::dashed_line(&ell(e.half_w + clr / e.sin, e.half_h + clr), Stroke::new(0.8, c.gamma_multiply(0.8)), 4.0, 3.0));
                }
            }
            let p = &self.nets[e.net].net.pipes[e.pipe];
            clip.text(centre - egui::vec2(0.0, m.half(0.0, e.half_h).1 + 3.0), egui::Align2::CENTER_BOTTOM, format!("{} {} {}", self.nets[e.net].name, p.id, p.size_label()), font.clone(), col);
        }
        for (grip, s, z) in self.grips(&g) {
            let q = m.p(s, z);
            let on = self.drag.as_ref().is_some_and(|d| d.grip == grip);
            let c = match grip {
                Grip::Rim(..) => theme::PROFILE_PVI,
                _ => theme::POINT,
            };
            clip.rect_filled(Rect::from_center_size(q, egui::vec2(5.0, 5.0)), 0.0, if on { theme::SELECTED } else { c });
        }
        for cf in &self.conflicts {
            let Some((_, a)) = self.alignment() else { break };
            let Some((s, o)) = uv::station_offset(a, cf.x, cf.y) else { continue };
            if o.abs() > uv::ALONG_BAND {
                continue;
            }
            let q = m.p(s, cf.z);
            clip.circle_stroke(q, 8.0, Stroke::new(2.0, conflict_color(cf.kind)));
            clip.text(q + egui::vec2(9.0, -9.0), egui::Align2::LEFT_BOTTOM, &cf.id, font.clone(), conflict_color(cf.kind));
        }
        // Axis labels.
        let f2 = egui::FontId::proportional(10.0);
        let (sa, sb) = (m.s_at(m.rect.left()), m.s_at(m.rect.right()));
        painter.text(m.rect.left_bottom() + egui::vec2(0.0, 2.0), egui::Align2::LEFT_TOP, self.station_text(sa, 1), f2.clone(), theme::TEXT_DIM);
        painter.text(m.rect.right_bottom() + egui::vec2(0.0, 2.0), egui::Align2::RIGHT_TOP, self.station_text(sb, 1), f2.clone(), theme::TEXT_DIM);
        painter.text(m.rect.left_top() - egui::vec2(2.0, 0.0), egui::Align2::RIGHT_TOP, format!("{:.1}", m.z_at(m.rect.top())), f2.clone(), theme::TEXT_DIM);
        painter.text(m.rect.left_bottom() - egui::vec2(2.0, 0.0), egui::Align2::RIGHT_BOTTOM, format!("{:.1}", m.z_at(m.rect.bottom())), f2, theme::TEXT_DIM);
    }

    /// The clearance envelope's distance round a pipe of kind `other` with
    /// a `sel` pipe selected: the vertical rule of the pair; around the
    /// selected pipe itself the largest of its rules.
    fn envelope(&self, sel: NetKind, other: NetKind, own: bool) -> f64 {
        if own {
            self.nets.iter().map(|n| self.rules.pair(sel, n.net.kind).vertical).fold(0.0, f64::max)
        } else {
            self.rules.pair(sel, other).vertical
        }
    }

    fn section_pane(&mut self, ui: &mut egui::Ui, r: Rect) {
        let painter = Self::pane_frame(ui, r, &format!("Section at {}", self.station_text(self.station, 2)));
        // The station controls along the pane's top.
        let bar = Rect::from_min_size(r.left_top() + egui::vec2(160.0, 2.0), egui::vec2((r.width() - 170.0).max(60.0), 20.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let range = self.alignment().map(|(_, a)| (a.internal_start(), a.internal_start() + a.length));
        if let Some((s0, s1)) = range {
            if child.small_button("<").named("Station back").clicked() {
                self.station = (self.station - STEP).max(s0);
            }
            let r2 = child.add(egui::Slider::new(&mut self.station, s0..=s1).show_value(false));
            control::seen_value(r2, "Station", Kind::Field, || self.station_text(self.station, 2));
            if child.small_button(">").named("Station forward").clicked() {
                self.station = (self.station + STEP).min(s1);
            }
        }
        let resp = ui.interact(Rect::from_min_max(r.min + egui::vec2(0.0, 24.0), r.max), egui::Id::new("util-section"), Sense::click());
        let resp = control::seen(resp, "Section", Kind::Canvas);
        let Some((_, a)) = self.alignment() else { return };
        let (cuts, gaps) = self.section();
        let eg = self.ground.as_ref().map(|g| uv::section_ground(a, self.station, SECTION_HALF, 0.5, &|x, y| g.at(x, y))).unwrap_or_default();
        let fgs = self.finish.as_ref().map(|g| uv::section_ground(a, self.station, SECTION_HALF, 0.5, &|x, y| g.at(x, y))).unwrap_or_default();
        let fg_c = self.fg.as_ref().and_then(|p| p.elevation_at(self.station));
        let mut z: Option<(f64, f64)> = None;
        let mut add = |v: f64| z = Some(z.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))));
        for q in eg.iter().chain(&fgs) {
            add(q[1]);
        }
        for c in &cuts {
            add(c.bottom());
            add(c.top());
        }
        if let Some(f) = fg_c {
            add(f);
        }
        let Some((z0, z1)) = z else {
            painter.text(r.center(), egui::Align2::CENTER_CENTER, "Nothing here", egui::FontId::proportional(theme::font::LABEL), theme::TEXT_DIM);
            return;
        };
        let m = section_map(Rect::from_min_max(r.min + egui::vec2(40.0, 30.0), r.max - egui::vec2(10.0, 18.0)), z0, z1);
        let clip = painter.with_clip_rect(m.rect.expand(12.0));
        let pl = |pts: &[[f64; 2]], st: Stroke| {
            clip.add(egui::Shape::line(pts.iter().map(|q| m.p(q[0], q[1])).collect(), st));
        };
        pl(&eg, Stroke::new(1.5, theme::PROFILE_GROUND));
        pl(&fgs, Stroke::new(1.5, theme::PROFILE_DESIGN));
        if let Some(f) = fg_c {
            let q = m.p(0.0, f);
            clip.line_segment([q - egui::vec2(8.0, 0.0), q + egui::vec2(8.0, 0.0)], Stroke::new(2.0, theme::PROFILE_DESIGN));
        }
        clip.line_segment([m.p(0.0, z0), m.p(0.0, z1)], Stroke::new(0.5, theme::DIVIDER));
        let font = egui::FontId::proportional(10.0);
        let sel_kind = match self.selected {
            Some(Sel::Pipe(k, _)) => Some(self.nets[k].net.kind),
            _ => None,
        };
        for c in &cuts {
            let col = kind_color(c.kind);
            let sel = self.selected == Some(Sel::Pipe(c.net, c.pipe));
            let st = Stroke::new(if sel { 2.2 } else { 1.4 }, if sel { theme::SELECTED } else { col });
            let (hw, hh) = c.half();
            let centre = m.p(c.offset, c.zc());
            let outline = |gw: f64, gh: f64| -> Vec<Pos2> {
                if c.circular() {
                    let rr = (gh * m.kx) as f32;
                    (0..=40).map(|t| t as f32 * std::f32::consts::TAU / 40.0).map(|t| centre + egui::vec2(rr * t.cos(), rr * t.sin())).collect()
                } else {
                    let (a, b) = ((gw * m.kx) as f32, (gh * m.kx) as f32);
                    vec![centre + egui::vec2(-a, -b), centre + egui::vec2(a, -b), centre + egui::vec2(a, b), centre + egui::vec2(-a, b), centre + egui::vec2(-a, -b)]
                }
            };
            clip.add(egui::Shape::line(outline(hw, hh), st));
            clip.add(egui::Shape::line(outline(hw - c.wall, hh - c.wall), Stroke::new(0.8, col.gamma_multiply(0.7))));
            if let Some(k) = sel_kind {
                let clr = self.envelope(k, c.kind, sel);
                clip.extend(egui::Shape::dashed_line(&outline(hw + clr, hh + clr), Stroke::new(0.8, col.gamma_multiply(0.8)), 4.0, 3.0));
            }
            clip.text(centre + egui::vec2(0.0, -(hh * m.kx) as f32 - 3.0), egui::Align2::CENTER_BOTTOM, self.cut_label(c), font.clone(), col);
        }
        for gp in &gaps {
            let (a, b) = (&cuts[gp.a], &cuts[gp.b]);
            let col = if gp.ok() { theme::TEXT_DIM } else { theme::DANGER };
            let (pa, pb) = (m.p(a.offset, a.zc()), m.p(b.offset, b.zc()));
            clip.extend(egui::Shape::dashed_line(&[pa, pb], Stroke::new(0.8, col), 3.0, 3.0));
            clip.text(pa + (pb - pa) / 2.0 + egui::vec2(0.0, 10.0), egui::Align2::CENTER_TOP, format!("{:.2} / {:.2} {}", gp.clear, gp.required, if gp.vertical { "V" } else { "H" }), font.clone(), col);
        }
        painter.text(m.rect.left_bottom() + egui::vec2(0.0, 2.0), egui::Align2::LEFT_TOP, format!("{:.0}", -SECTION_HALF), font.clone(), theme::TEXT_DIM);
        painter.text(m.rect.right_bottom() + egui::vec2(0.0, 2.0), egui::Align2::RIGHT_TOP, format!("{:+.0}", SECTION_HALF), font.clone(), theme::TEXT_DIM);
        painter.text(m.rect.left_top() - egui::vec2(2.0, 0.0), egui::Align2::RIGHT_TOP, format!("{:.1}", m.z_at(m.rect.top())), font.clone(), theme::TEXT_DIM);
        if resp.clicked() {
            if let Some(at) = resp.interact_pointer_pos() {
                let (o, zz) = (m.s_at(at.x), m.z_at(at.y));
                let hit = cuts.iter().find(|c| (c.offset - o).hypot(c.zc() - zz) <= c.half().1 + GRIP_PX as f64 / m.kx);
                self.select(hit.map(|c| Sel::Pipe(c.net, c.pipe)));
            }
        }
    }
}

/// The section's map: offsets −half…+half across, at 1:1 (no
/// exaggeration, so pipes are circles), elevations centred.
pub fn section_map(rect: Rect, z0: f64, z1: f64) -> ProfMap {
    ProfMap::fit(rect, (-SECTION_HALF, SECTION_HALF, z0, z1), 1.0)
}

/// Set pipe `i`'s start (`at_end` false) or end invert to `z` and lock it
/// (layout keeps it); a water pipe's profile end follows.
pub fn set_end(net: &mut PipeNetwork, i: usize, at_end: bool, z: f64) {
    let p = &mut net.pipes[i];
    if at_end {
        p.inv_end = z;
        if let Some(v) = p.profile.last_mut() {
            v[1] = z;
        }
    } else {
        p.inv_start = z;
        if let Some(v) = p.profile.first_mut() {
            v[1] = z;
        }
    }
    p.locked = true;
}

/// Move structure `s`'s lowest invert to `z`: every pipe end at it by the
/// same amount (the drops there are kept).
pub fn move_struct_invert(net: &mut PipeNetwork, s: usize, z: f64) -> Result<(), String> {
    let low = net.lowest_invert(s).ok_or("The structure has no pipes")?;
    let dz = z - low;
    let id = net.structures[s].id.clone();
    for i in 0..net.pipes.len() {
        let (from, to) = (net.pipes[i].from.eq_ignore_ascii_case(&id), net.pipes[i].to.eq_ignore_ascii_case(&id));
        if from {
            let v = net.pipes[i].inv_start + dz;
            set_end(net, i, false, v);
        }
        if to {
            let v = net.pipes[i].inv_end + dz;
            set_end(net, i, true, v);
        }
    }
    Ok(())
}

/// The alignment's plan line.
fn align_stroke(a: &Alignment) -> Vec<Point> {
    a.elements.iter().flat_map(|e| e.stroke(0.1)).collect()
}

/// Plan distance from `q` to segment `a`–`b`.
fn seg_dist(q: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 < 1e-12 { 0.0 } else { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    (q[0] - a[0] - t * dx).hypot(q[1] - a[1] - t * dy)
}

impl eframe::App for UtilApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(driver) = &mut self.drive {
            driver.tick(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(task) = &mut self.screenshot {
            if task.tick(&ctx) {
                self.screenshot = None;
                self.allow_close = true;
                self.close_now = true;
            }
        }
        if self.drive.as_ref().is_some_and(Driver::finished) {
            self.drive = None;
            self.allow_close = true;
            self.close_now = true;
            println!("{}", self.state_line());
        }
        self.keys(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        self.draw(ui);
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl UtilApp {
    /// Ctrl+S, Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z (not while a field is typed in).
    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (s, z, y, shift) = ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::S), i.modifiers.command && i.key_pressed(egui::Key::Z), i.modifiers.command && i.key_pressed(egui::Key::Y), i.modifiers.shift));
        if s && self.dirty() {
            self.do_save();
        }
        if z && shift || y {
            self.redo();
        } else if z {
            self.undo();
        }
    }
}

/// The window title.
pub fn title(folder: &Path, align: Option<&str>) -> String {
    let p = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project");
    match align {
        Some(a) => format!("{} — {p} — {a}", crate::ui_kit::window_name::UTILITIES),
        None => format!("{} — {p}", crate::ui_kit::window_name::UTILITIES),
    }
}

#[cfg(test)]
#[path = "utilities_window_tests.rs"]
mod tests;
