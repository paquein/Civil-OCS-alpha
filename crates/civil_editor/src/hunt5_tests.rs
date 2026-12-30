// SPDX-License-Identifier: GPL-3.0-only
//! Hunt 5 (2026-12-02): the editor windows driven with no screen.
//!
//! Each window is run whole (its `eframe::App::ui`) in an egui context
//! with no display, and a `--drive` script presses its controls by name,
//! as `tools/drive/*.txt` do on the test display. [`explore`] is the
//! hunt's own tool (ignored: it reads a project copy named by the
//! environment); the tests after it are the regressions for what it found,
//! on fixtures of their own.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::control;
use crate::drive::{Driver, Script};

pub const W: f32 = 1700.0;
pub const H: f32 = 1000.0;

/// A window run with no display: the egui context, the clock and the
/// frame its `ui` takes.
pub struct Headless {
    ctx: egui::Context,
    frame: eframe::Frame,
    time: f64,
    /// Set by a frame that asked to close the window (the window's own
    /// close went through).
    pub closed: bool,
    /// Every text the last frame painted, in paint order: the window as
    /// the user reads it.
    pub texts: Vec<String>,
    /// Where each of [`Self::texts`] was painted (its middle).
    pub places: Vec<egui::Pos2>,
}

/// The texts in `shape`, in paint order.
fn texts_of(shape: &egui::Shape, out: &mut Vec<String>, places: &mut Vec<egui::Pos2>) {
    match shape {
        egui::Shape::Text(t) => {
            let text = t.galley.text().trim().to_owned();
            if !text.is_empty() {
                out.push(text);
                places.push(t.pos + t.galley.rect.center().to_vec2());
            }
        }
        egui::Shape::Vec(list) => list.iter().for_each(|s| texts_of(s, out, places)),
        _ => {}
    }
}

impl Headless {
    pub fn new() -> Self {
        control::enable_registry();
        Self { ctx: egui::Context::default(), frame: eframe::Frame::_new_kittest(), time: 0.0, closed: false, texts: Vec::new(), places: Vec::new() }
    }

    /// One frame with `raw` as its input. `roll`: this frame starts the
    /// control registry's next frame itself (a driver's tick does it too).
    fn pass(&mut self, app: &mut dyn eframe::App, mut raw: egui::RawInput, roll: bool) {
        if roll {
            control::frame_start();
        }
        raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(W, H)));
        raw.time = Some(self.time);
        self.time += 1.0 / 30.0;
        let frame = &mut self.frame;
        let mut output = self.ctx.run_ui(raw, |ui| app.ui(ui, frame));
        output.textures_delta.clear();
        self.texts.clear();
        self.places.clear();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut self.texts, &mut self.places);
        }
        for (_, viewport) in &output.viewport_output {
            for command in &viewport.commands {
                match command {
                    egui::ViewportCommand::Close => self.closed = true,
                    egui::ViewportCommand::CancelClose => self.closed = false,
                    _ => {}
                }
            }
        }
    }

    /// Frames with no input, for the window to settle.
    pub fn settle(&mut self, app: &mut dyn eframe::App, frames: usize) {
        for _ in 0..frames {
            self.pass(app, egui::RawInput::default(), true);
        }
    }

    /// Run `script` (drive lines; a short wait goes before each) on `app`.
    /// The line a step could not do is the error.
    pub fn drive(&mut self, app: &mut dyn eframe::App, script: &str) -> Result<(), String> {
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            // A press of a control that is not there is the script's
            // error here, not a skipped step.
            if let Some(name) = line.strip_prefix("press ") {
                self.settle(app, 2);
                control::shown_center(name.trim()).map_err(|e| format!("{line}: {e}"))?;
            }
            let script = Script::parse(Path::new("/scripts/hunt5.txt"), &format!("wait 0.1\n{line}\n"))?;
            let mut driver = Driver::new(script);
            for _ in 0..2000 {
                if driver.finished() {
                    break;
                }
                let mut raw = egui::RawInput { time: Some(self.time), ..Default::default() };
                driver.tick(&self.ctx, &mut raw);
                self.pass(app, raw, false);
            }
            if !driver.finished() {
                return Err(format!("{line}: the step did not finish"));
            }
            self.settle(app, 4);
        }
        Ok(())
    }

    /// The window's own close (the title bar's X).
    pub fn close(&mut self, app: &mut dyn eframe::App) {
        let mut raw = egui::RawInput::default();
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        self.pass(app, raw, true);
        self.settle(app, 3);
    }
}

/// Every control the last frame drew, one per line: `kind name [= value]`,
/// with `(off)` on a disabled one and `(hidden)` on one out of view.
pub fn shown() -> Vec<String> {
    control::test_shown_controls()
        .into_iter()
        .map(|c| {
            format!(
                "{} {}{}{}{}",
                c.kind.name(),
                c.name,
                c.value.map(|v| format!(" = {v}")).unwrap_or_default(),
                if c.enabled { "" } else { " (off)" },
                if c.visible { "" } else { " (hidden)" }
            )
        })
        .collect()
}

/// True when the last frame drew a control named `name`.
pub fn has(name: &str) -> bool {
    control::test_shown_controls().iter().any(|c| c.name == name)
}

impl Headless {
    /// Click the middle of the last painted text that holds `part` (a
    /// list row, say, that has no control name).
    pub fn click_text(&mut self, app: &mut dyn eframe::App, part: &str) -> Result<(), String> {
        let at = self.texts.iter().rposition(|t| t.contains(part)).map(|i| self.places[i]).ok_or_else(|| format!("no text holds '{part}'"))?;
        self.drive(app, &format!("click {} {}", at.x, at.y))
    }

    /// True when the last frame painted a text holding `part`.
    pub fn reads(&self, part: &str) -> bool {
        self.texts.iter().any(|t| t.contains(part))
    }
}

/// The value of the control `name` in the last frame.
pub fn value_of(name: &str) -> Option<String> {
    control::test_shown_controls().into_iter().find(|c| c.name == name).and_then(|c| c.value)
}

/// Every project data file under `dir` with its bytes, the version
/// history left out.
pub fn files(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                if rel != "history" {
                    walk(root, &path, out);
                }
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.insert(rel, bytes);
            }
        }
    }
    let mut out = Default::default();
    walk(dir, dir, &mut out);
    out
}

/// The window `HUNT5_KIND` names on the project copy `HUNT5_PROJECT`.
fn window(kind: &str, folder: PathBuf, open: Option<&str>) -> Box<dyn eframe::App> {
    use crate::profile_pane::ViewMode;
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_owned();
    let project = civil_engine::project::Project::new(&name, &folder);
    let library = folder.join("composer");
    match kind {
        "plan" | "profile" | "both" => {
            let mode = match kind {
                "plan" => ViewMode::Plan,
                "profile" => ViewMode::Profile,
                _ => ViewMode::Both,
            };
            Box::new(crate::app::EditorApp::hunt_open(project, open.expect("HUNT5_OPEN: the alignment"), mode).expect("the alignment opens"))
        }
        "composer" => Box::new(crate::composer::ComposerApp::hunt_open(library, Some(folder), None, None, open)),
        "assembly" => Box::new(crate::composer::ComposerApp::hunt_open(library, Some(folder), Some(crate::composer::StartTab::Assembly), None, open)),
        "corridor" => Box::new(crate::composer::ComposerApp::hunt_open(library, Some(folder), Some(crate::composer::StartTab::Corridor), open, None)),
        "sections" => Box::new(crate::sections_window::SectionsApp::hunt_open(project, open, None)),
        "super" => Box::new(crate::super_window::SuperApp::hunt_open(project, open)),
        "drainage" => Box::new(crate::drainage_window::DrainageApp::hunt_open(project, open)),
        "utilities" => Box::new(crate::utilities_window::UtilApp::open_folder(folder, open, None, None).expect("the utilities window opens")),
        "reports" => Box::new(crate::reports_window::ReportsApp::open_folder(folder, open, None)),
        other => panic!("HUNT5_KIND={other}: plan, profile, both, composer, assembly, corridor, sections, super, drainage, utilities or reports"),
    }
}

/// The hunt's tool: `HUNT5_KIND` on `HUNT5_PROJECT` (a copy), `HUNT5_OPEN`
/// opened, then `HUNT5_SCRIPT`'s lines one at a time. After each line it
/// prints what changed among the controls and the project's files. Beside
/// the drive steps a line may be `dump` (every control), `tables`, `x`
/// (the window's own close), `text` (every text the window paints), `t`
/// (the texts new since the last one) or `find <text>` (the controls whose name or
/// value holds it).
#[test]
#[ignore = "the hunt's tool: reads HUNT5_KIND, HUNT5_PROJECT, HUNT5_OPEN and HUNT5_SCRIPT"]
fn explore() {
    let kind = std::env::var("HUNT5_KIND").expect("HUNT5_KIND");
    let folder = PathBuf::from(std::env::var("HUNT5_PROJECT").expect("HUNT5_PROJECT"));
    let open = std::env::var("HUNT5_OPEN").ok().filter(|o| !o.is_empty());
    let script = std::env::var("HUNT5_SCRIPT").ok().map(|p| std::fs::read_to_string(p).expect("HUNT5_SCRIPT reads")).unwrap_or_default();
    let mut app = window(&kind, folder.clone(), open.as_deref());
    let mut h = Headless::new();
    h.settle(app.as_mut(), 6);
    let mut before = shown();
    let mut on_disk = files(&folder);
    let mut read: Vec<String> = Vec::new();
    println!("== opened: {} controls", before.len());
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        println!("\n>> {line}");
        match line {
            "dump" => {
                for c in shown() {
                    println!("   {c}");
                }
                continue;
            }
            "tables" => {
                for t in control::test_shown_tables() {
                    println!("   table {} {:?}", t.name, t.header);
                    for r in t.rows.iter().take(40) {
                        println!("     {r:?}");
                    }
                }
                continue;
            }
            "x" => h.close(app.as_mut()),
            "text" | "t" => {
                // `t`: only what the last `t` or `text` did not show.
                for t in h.texts.iter().filter(|t| line == "text" || !read.contains(*t)) {
                    println!("   T {}", t.replace('\n', " / "));
                }
                read = h.texts.clone();
                continue;
            }
            _ if line.starts_with("clicktext ") => {
                if let Err(e) = h.click_text(app.as_mut(), line[10..].trim()) {
                    println!("   !! {e}");
                }
            }
            _ if line.starts_with("find ") => {
                let want = line[5..].to_lowercase();
                for c in shown().into_iter().filter(|c| c.to_lowercase().contains(&want)) {
                    println!("   {c}");
                }
                continue;
            }
            _ => {
                if let Err(e) = h.drive(app.as_mut(), line) {
                    println!("   !! {e}");
                }
            }
        }
        let now = shown();
        for c in now.iter().filter(|c| !before.contains(c)) {
            println!("   + {c}");
        }
        for c in before.iter().filter(|c| !now.contains(c)) {
            println!("   - {c}");
        }
        before = now;
        let disk = files(&folder);
        for (path, bytes) in &disk {
            match on_disk.get(path) {
                None => println!("   file + {path}"),
                Some(old) if old != bytes => println!("   file ~ {path}"),
                _ => {}
            }
        }
        for path in on_disk.keys().filter(|p| !disk.contains_key(*p)) {
            println!("   file - {path}");
        }
        on_disk = disk;
        if h.closed {
            println!("   (the window closed)");
        }
    }
}
