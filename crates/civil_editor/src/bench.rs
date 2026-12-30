// SPDX-License-Identifier: GPL-3.0-only
//! `--bench`: measure the plan canvas before tuning it. It opens the real
//! window (frame times are only honest with a real surface), draws three
//! phases of frames — fitted, zoomed in, and panning — and prints wall frame
//! times and the time this crate spends building shapes. The view build time
//! is measured in `main`, around `AlignmentView::build` (contour generation
//! included), and handed in here.

use std::time::Instant;

use civil_engine::view::AlignmentView;
use eframe::egui;

use crate::camera::Camera;
use crate::render::plan_stats;

/// What the bench knows before the window exists.
pub struct BenchInfo {
    pub project: String,
    /// Renderer string, filled in when the GL context is created.
    pub renderer: String,
    pub machine: String,
    /// Whether the app drains GL work before each sample, so the frame
    /// times include GPU rendering.
    pub gpu_finish: bool,
    /// Wall times of each `AlignmentView::build`, milliseconds.
    pub build_ms: Vec<f64>,
}

struct Phase {
    name: &'static str,
    /// Fit scale times this.
    zoom: f64,
    /// Screen points the camera drifts east each frame, for panning.
    pan_px: f32,
}

impl Phase {
    /// Screen points of pan drift by the last frame of the phase: the
    /// per-frame step accumulates from zero.
    fn drift_px(&self, warmup: usize, sample: usize) -> f64 {
        self.pan_px as f64 * (warmup + sample) as f64
    }
}

pub struct BenchRun {
    phases: Vec<Phase>,
    at: usize,
    frame: usize,
    warmup: usize,
    sample: usize,
    last_end: Option<Instant>,
    /// Wall frame times and paint (shape-building) times per phase.
    wall: Vec<Vec<f64>>,
    paint: Vec<Vec<f64>>,
    info: BenchInfo,
    /// The fitted camera the phases start from.
    fit: Camera,
    done: bool,
}

impl BenchRun {
    pub fn new(fit: Camera, info: BenchInfo) -> Self {
        let phases = vec![
            Phase { name: "fit", zoom: 1.0, pan_px: 0.0 },
            Phase { name: "zoomed", zoom: 12.0, pan_px: 0.0 },
            Phase { name: "panning", zoom: 1.0, pan_px: 6.0 },
        ];
        let n = phases.len();
        Self {
            phases,
            at: 0,
            frame: 0,
            warmup: 10,
            sample: 60,
            last_end: None,
            wall: vec![Vec::new(); n],
            paint: vec![Vec::new(); n],
            info,
            fit,
            done: false,
        }
    }

    /// The camera a phase starts from: the fitted camera, zoomed by the
    /// phase's factor. Panning starts fitted and drifts from there.
    fn start_camera(&self, at: usize) -> Camera {
        let mut cam = self.fit;
        cam.scale *= self.phases[at].zoom;
        cam
    }

    /// Run one frame's bookkeeping after painting: record the previous
    /// frame's interval, advance the phase when its frames are done, and
    /// set the camera for the next frame. Returns true exactly once, when
    /// every phase has been measured.
    pub fn tick(&mut self, camera: &mut Camera, paint_ms: f64, ctx: &egui::Context) -> bool {
        if self.done {
            return false;
        }
        // Frame indices: 0 has no interval; 1..=warmup warm up; then
        // `sample` measured frames.
        if self.frame > self.warmup {
            if let Some(last) = self.last_end {
                self.wall[self.at].push(last.elapsed().as_secs_f64() * 1000.0);
                self.paint[self.at].push(paint_ms);
            }
        }
        self.last_end = Some(Instant::now());
        self.frame += 1;

        let total = self.warmup + self.sample + 1;
        if self.frame >= total {
            self.at += 1;
            self.frame = 0;
            self.last_end = None;
            if self.at >= self.phases.len() {
                self.done = true;
                return true;
            }
        }

        *camera = self.start_camera(self.at);
        let phase = &self.phases[self.at];
        if phase.pan_px != 0.0 {
            // Every frame starts from the fitted camera, so the step has to
            // accumulate: pan by the distance travelled so far, not by one
            // fixed offset.
            let drift_px = phase.pan_px * self.frame as f32;
            camera.center.e += drift_px as f64 / camera.scale;
        }
        ctx.request_repaint();
        false
    }
}

impl BenchRun {
    /// Print the report the leader asked for: line and vertex counts, build
    /// time, and frame times at fit, zoomed in and while panning.
    pub fn report(&self, view: &AlignmentView, ctx: &egui::Context) {
        let rect = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        println!("civil-editor bench");
        println!("  project:    {}", self.info.project);
        println!("  alignment:  {}", view.name);
        println!("  machine:    {}", self.info.machine);
        println!(
            "  profile:    {}",
            if cfg!(debug_assertions) { "debug (unoptimized; not comparable with release)" } else { "release" }
        );
        println!("  renderer:   {}", self.info.renderer);
        println!(
            "  window:     {:.0} x {:.0} points = {:.0} x {:.0} pixels (scale {ppp:.2})",
            rect.width(),
            rect.height(),
            rect.width() * ppp,
            rect.height() * ppp
        );
        if self.info.gpu_finish {
            println!(
                "  pacing:     vsync off (swap with vsync hangs here); glFinish before each sample, so GPU work is included (serialized, an upper bound); not display-capped"
            );
        } else {
            println!(
                "  pacing:     vsync off (swap with vsync hangs here); no GL context, so frame times are CPU-side only"
            );
        }
        if let Some((median, min, max)) = three(self.info.build_ms.iter().copied()) {
            println!(
                "  view build: {median:.1} ms median of {} (min {min:.1}, max {max:.1}); contour generation included",
                self.info.build_ms.len()
            );
        }
        let stats = plan_stats(view);
        let lines: usize = stats.iter().map(|s| s.lines).sum();
        let vertices: usize = stats.iter().map(|s| s.vertices).sum();
        let points: usize = stats.iter().map(|s| s.points).sum();
        println!("  geometry:   {lines} lines, {vertices} vertices, {points} points");
        for stat in &stats {
            println!(
                "    {:<30} {:>7} lines {:>9} vertices {:>9} points",
                stat.layer, stat.lines, stat.vertices, stat.points
            );
        }
        println!("  frames:     {} measured per phase after {} warm-up", self.sample, self.warmup);
        for (i, phase) in self.phases.iter().enumerate() {
            let wall = &self.wall[i];
            let paint = &self.paint[i];
            let drift_px = phase.drift_px(self.warmup, self.sample);
            let drift = if drift_px != 0.0 {
                let metres = drift_px / self.start_camera(i).scale;
                format!(" | drifts {drift_px:.0} px ({metres:.1} m east) over {} frames", self.warmup + self.sample)
            } else {
                String::new()
            };
            println!(
                "    {:<10} wall median {:>7.2} ms  p95 {:>7.2}  max {:>7.2} | paint median {:>6.2} ms{drift}",
                phase.name,
                percentile(wall, 0.5),
                percentile(wall, 0.95),
                wall.iter().copied().fold(0.0, f64::max),
                percentile(paint, 0.5),
            );
        }
    }
}

/// The machine line: OS, architecture, CPU model and hostname, so a number
/// means something later.
pub fn machine_line() -> String {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_owned()))
        })
        .unwrap_or_else(|| "unknown CPU".to_owned());
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_owned()).unwrap_or_default();
    let os = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    if host.is_empty() {
        format!("{os} · {cpu}")
    } else {
        format!("{os} · {cpu} · {host}")
    }
}

/// Median, minimum and maximum of at least one value.
fn three(values: impl Iterator<Item = f64>) -> Option<(f64, f64, f64)> {
    let v: Vec<f64> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    let min = v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some((percentile(&v, 0.5), min, max))
}

/// The `p` quantile (0..=1), nearest rank. An empty slice is `NaN`.
fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let idx = ((v.len() - 1) as f64 * p).round() as usize;
    v[idx.min(v.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_uses_nearest_rank() {
        let v = [4.0, 1.0, 3.0, 2.0, 5.0];
        assert_eq!(percentile(&v, 0.5), 3.0);
        assert_eq!(percentile(&v, 0.0), 1.0);
        assert_eq!(percentile(&v, 1.0), 5.0);
        assert_eq!(percentile(&v, 0.95), 5.0);
        assert!(percentile(&[], 0.5).is_nan());
    }

    #[test]
    fn pan_drift_accumulates_once_per_frame() {
        let panning = Phase { name: "panning", zoom: 1.0, pan_px: 6.0 };
        assert_eq!(panning.drift_px(10, 60), 420.0);
        let still = Phase { name: "fit", zoom: 1.0, pan_px: 0.0 };
        assert_eq!(still.drift_px(10, 60), 0.0);
    }

    #[test]
    fn three_reports_median_min_max() {
        let (median, min, max) = three([9.0, 1.0, 5.0].into_iter()).unwrap();
        assert_eq!((median, min, max), (5.0, 1.0, 9.0));
        assert_eq!(three(std::iter::empty()), None);
    }
}
