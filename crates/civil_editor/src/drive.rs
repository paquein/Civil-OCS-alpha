// SPDX-License-Identifier: GPL-3.0-only
//! `--drive <script>`: run the window from a script of clicks, drags, typed
//! text, keys, waits and screenshots, with no desktop tools.
//!
//! The steps are injected in [`eframe::App::raw_input_hook`], so they reach
//! egui as if the user had typed and clicked. The window keeps repainting
//! while a script runs and closes itself a few frames after the last step.
//! Screenshots are the window's own framebuffer (`ViewportCommand::Screenshot`),
//! never the desktop's.
//!
//! One step per line; `#` starts a comment. Lines:
//!
//! ```text
//! click  X Y            move there, press, release
//! drag   X1 Y1 X2 Y2    press at the first point, move, release at the second
//! type   TEXT           type TEXT as text input (the rest of the line)
//! key    KEY            press and release a key, written ctrl+shift+z, enter
//!                       or a letter by itself (`key F` is Fit)
//! wait   SECONDS        let the window run for that long
//! scroll X Y DY         put the pointer there and turn the wheel DY points
//!                       (negative scrolls down)
//! scrollh X Y DX        turn a sideways wheel DX points (negative scrolls
//!                       the view right, as negative DY scrolls it down)
//! shot   PATH           save the window's own image as a PPM; a relative path
//!                       is beside the script
//! embed                 draw child viewports (the live test's window) inside
//!                       the main window, so shots show them and clicks reach
//!                       them; a driven run only, never a real one
//! close                 the window's own close, as its title bar's X sends it
//! press  NAME           click the middle of the control the last frame drew
//!                       as NAME (the names `--mcp` lists: "Save", "Undo",
//!                       "Open subassembly: Lane"…), so a script keeps its aim
//!                       when the layout moves; a missing, disabled or hidden
//!                       control is reported and the step is skipped
//! ```
//!
//! Coordinates are egui points from the window's top-left, the same numbers
//! [`screenshot::write_ppm`] writes at 1 pixel per point. A negative X or Y
//! counts from the right or bottom edge instead, so a script keeps its aim
//! when the window is resized by the compositor.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::control::{self, Live, Plan};
use crate::screenshot;

/// Frames drawn after the last step so the window settles (a click is
/// handled after the table above it was drawn) before it closes.
const SETTLE_FRAMES: u32 = 4;
/// Pointer moves a drag makes between its two ends.
const DRAG_MOVES: usize = 4;
/// A screenshot reply that never comes (a window that is not painted, say)
/// stops holding the script after this long.
const SHOT_TIMEOUT: Duration = Duration::from_secs(5);

/// One scripted action.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Click { x: f32, y: f32 },
    Drag { from: egui::Pos2, to: egui::Pos2 },
    Type(String),
    Key { key: egui::Key, modifiers: egui::Modifiers },
    Wait(f64),
    Scroll { x: f32, y: f32, delta: f32 },
    /// A sideways wheel turn (a horizontal two-finger swipe, or a tilt
    /// wheel): negative scrolls the view right, as the vertical step's
    /// negative scrolls it down.
    ScrollH { x: f32, y: f32, delta: f32 },
    Shot(PathBuf),
    /// Draw child viewports (the live test's window) inside the main window
    /// instead of in OS windows of their own. A driven run's shots and
    /// clicks then reach them, since a child viewport's own window is
    /// painted outside the main window's framebuffer.
    EmbedViewports,
    /// The window's own close (the title bar's X), sent as the backend
    /// would send it, so the window's close handling runs.
    CloseWindow,
    /// Click the control the last frame drew under this name.
    Press(String),
}

/// A parsed script and the line each step came from, for error messages.
#[derive(Debug, PartialEq)]
pub struct Script {
    pub steps: Vec<Step>,
}

#[derive(Debug, PartialEq)]
pub struct Step {
    pub line: usize,
    pub action: Action,
}

impl Script {
    /// Parse `text`; `path` is the script's own path, which a relative
    /// `shot` path is resolved against.
    pub fn parse(path: &Path, text: &str) -> Result<Self, String> {
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let mut steps = Vec::new();
        for (number, raw) in text.lines().enumerate() {
            let line = number + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let action = parse_action(line, raw, base)?;
            steps.push(Step { line, action });
        }
        if steps.is_empty() {
            return Err(format!("{} has no steps", path.display()));
        }
        Ok(Self { steps })
    }

    /// Read and parse a script file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text =
            std::fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        Self::parse(path, &text)
    }
}

fn parse_action(line: usize, raw: &str, base: &Path) -> Result<Action, String> {
    let text = raw.trim();
    let (command, rest) = match text.split_once(char::is_whitespace) {
        Some((command, rest)) => (command, rest.trim()),
        None => (text, ""),
    };
    let fail = |why: String| Err(format!("line {line}: {why}"));
    match command {
        "click" => {
            let numbers: Vec<&str> = rest.split_whitespace().collect();
            if numbers.len() != 2 {
                return fail("click needs X and Y".to_owned());
            }
            Ok(Action::Click { x: number(line, "X", numbers[0])?, y: number(line, "Y", numbers[1])? })
        }
        "drag" => {
            let numbers: Vec<&str> = rest.split_whitespace().collect();
            if numbers.len() != 4 {
                return fail("drag needs X1 Y1 X2 Y2".to_owned());
            }
            Ok(Action::Drag {
                from: egui::pos2(
                    number(line, "X1", numbers[0])?,
                    number(line, "Y1", numbers[1])?,
                ),
                to: egui::pos2(
                    number(line, "X2", numbers[2])?,
                    number(line, "Y2", numbers[3])?,
                ),
            })
        }
        "type" => {
            // The text is the rest of the line as typed, spaces included.
            let text = raw.trim_start().strip_prefix("type").unwrap_or("").strip_prefix(' ').unwrap_or("");
            if text.is_empty() {
                return fail("type needs the text to type".to_owned());
            }
            Ok(Action::Type(text.to_owned()))
        }
        "scrollh" => {
            let numbers: Vec<&str> = rest.split_whitespace().collect();
            if numbers.len() != 3 {
                return fail("scrollh needs X Y DX".to_owned());
            }
            Ok(Action::ScrollH {
                x: number(line, "X", numbers[0])?,
                y: number(line, "Y", numbers[1])?,
                delta: number(line, "DX", numbers[2])?,
            })
        }
        "key" => match parse_key_chord(rest) {
            Ok((key, modifiers)) => Ok(Action::Key { key, modifiers }),
            Err(message) => fail(message),
        },
        "wait" => {
            let value = rest.split_whitespace().next().unwrap_or("");
            let seconds = value.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
            let Some(seconds) = seconds else {
                return fail(format!("wait needs a number of seconds, got '{rest}'"));
            };
            Ok(Action::Wait(seconds))
        }
        "scroll" => {
            let numbers: Vec<&str> = rest.split_whitespace().collect();
            if numbers.len() != 3 {
                return fail("scroll needs X Y DY".to_owned());
            }
            Ok(Action::Scroll {
                x: number(line, "X", numbers[0])?,
                y: number(line, "Y", numbers[1])?,
                delta: number(line, "DY", numbers[2])?,
            })
        }
        "close" => {
            if !rest.is_empty() {
                return fail("close takes no arguments".to_owned());
            }
            Ok(Action::CloseWindow)
        }
        "shot" => {
            if rest.is_empty() {
                return fail("shot needs a path".to_owned());
            }
            let path = PathBuf::from(rest);
            let path = if path.is_absolute() { path } else { base.join(path) };
            Ok(Action::Shot(path))
        }
        "press" => {
            if rest.is_empty() {
                return fail("press needs a control name".to_owned());
            }
            Ok(Action::Press(rest.to_owned()))
        }
        "embed" => {
            if !rest.is_empty() {
                return fail("embed takes no arguments".to_owned());
            }
            Ok(Action::EmbedViewports)
        }
        other => fail(format!("unknown step '{other}' (click, press, drag, type, key, wait, scroll, scrollh, shot, embed or close)")),
    }
}

/// A key written as `ctrl+shift+z` or `enter`.
pub fn parse_key_chord(spec: &str) -> Result<(egui::Key, egui::Modifiers), String> {
    let tokens: Vec<&str> = spec.split('+').map(str::trim).filter(|t| !t.is_empty()).collect();
    let Some((name, modifiers)) = tokens.split_last() else {
        return Err("key needs a key name, like enter or ctrl+z".to_owned());
    };
    let mut flags = egui::Modifiers::NONE;
    for modifier in modifiers {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => flags.ctrl = true,
            "shift" => flags.shift = true,
            "alt" => flags.alt = true,
            "cmd" | "command" | "super" => {
                flags.mac_cmd = true;
                flags.command = true;
            }
            other => return Err(format!("'{other}' is not a modifier (ctrl, shift, alt or cmd)")),
        }
    }
    // ctrl is the command key away from macOS, as the window's keyboard
    // shortcuts read it.
    flags.command |= flags.ctrl;
    let Some(key) = key_by_name(name) else {
        return Err(format!("'{name}' is not a key name"));
    };
    Ok((key, flags))
}

fn number(line: usize, name: &str, text: &str) -> Result<f32, String> {
    text.parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("line {line}: {name} '{text}' is not a number"))
}

/// The key names a script may use. The names are the ones a person would
/// write: letters and digits stand for themselves, and the rest are spelled
/// out.
fn key_by_name(name: &str) -> Option<egui::Key> {
    use egui::Key;
    let lower = name.to_ascii_lowercase();
    let key = match lower.as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" | "arrowup" => Key::ArrowUp,
        "down" | "arrowdown" => Key::ArrowDown,
        "left" | "arrowleft" => Key::ArrowLeft,
        "right" | "arrowright" => Key::ArrowRight,
        "insert" => Key::Insert,
        "plus" => Key::Plus,
        "minus" => Key::Minus,
        "period" | "dot" => Key::Period,
        "comma" => Key::Comma,
        "slash" => Key::Slash,
        "semicolon" => Key::Semicolon,
        "equals" => Key::Equals,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => {
            // A single letter, digit or punctuation character names its key.
            let mut chars = lower.chars();
            let (Some(single), None) = (chars.next(), chars.next()) else {
                return None;
            };
            Key::from_name(&single.to_string())?
        }
    };
    Some(key)
}

/// Runs a [`Script`] one frame at a time.
#[derive(Debug)]
pub struct Driver {
    steps: Vec<Step>,
    /// The step being run; at `steps.len()` the script is over.
    at: usize,
    /// Which frame of a multi-frame step this is.
    sub: usize,
    /// The line the wait started on, for the elapsed check.
    deadline: f64,
    /// A screenshot asked for, its path and when the request went out.
    shot: Option<(PathBuf, Instant)>,
    /// Frames drawn since the last step ended.
    settle: u32,
    finished: bool,
    /// The live control channel, when the window runs with one: requests
    /// become steps here, and the driver never finishes.
    live: Option<Live>,
}

impl Driver {
    pub fn new(script: Script) -> Self {
        // A `press` step finds its control in the registry, which only
        // records while it is on.
        if script.steps.iter().any(|step| matches!(step.action, Action::Press(_))) {
            control::enable_registry();
        }
        Self {
            steps: script.steps,
            at: 0,
            sub: 0,
            deadline: 0.0,
            shot: None,
            settle: 0,
            finished: false,
            live: None,
        }
    }

    /// A driver with no script that takes its steps from a live control
    /// channel and never closes the window by itself.
    pub fn live(live: Live) -> Self {
        let mut driver = Self::new(Script { steps: Vec::new() });
        driver.live = Some(live);
        driver
    }

    /// True once the last step ran and the settling frames are drawn; the
    /// window should close.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// The step the script is on, for a failing test run to name it.
    #[cfg(test)]
    pub fn current_line(&self) -> Option<usize> {
        self.steps.get(self.at).map(|step| step.line)
    }

    /// Inject this frame's input. Called from `raw_input_hook`, before egui
    /// processes the frame.
    pub fn tick(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) -> bool {
        if self.finished {
            return true;
        }
        if self.live.is_none() && control::enabled() {
            control::frame_start();
        }
        if self.live.is_some() {
            control::frame_start();
            if let Some(live) = &self.live {
                live.set_ctx(ctx);
            }
            // A child window (the Live test) is an OS window clicks cannot
            // reach; with the channel on it draws inside the main one.
            ctx.set_embed_viewports(true);
            // Between requests the window idles; a request wakes it.
            if self.at >= self.steps.len() && self.shot.is_none() {
                self.live_pump(ctx);
            }
            if self.at >= self.steps.len() && self.shot.is_none() {
                if self.live.as_ref().is_some_and(|live| live.active.is_some()) {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(250));
                }
                return false;
            }
        }
        // The window repaints on input only; a script needs frames even while
        // it waits.
        ctx.request_repaint();

        // A screenshot is answered on a later frame, with the image in the
        // raw input. Write it and carry on.
        if let Some((path, asked)) = self.shot.take() {
            match screenshot_event(raw) {
                Some(image) => {
                    let written = if path.extension().is_some_and(|e| e == "png") {
                        screenshot::write_png(&path, &image)
                    } else {
                        screenshot::write_ppm(&path, &image)
                    };
                    if let Err(error) = written {
                        eprintln!("civil-editor: the screenshot could not be written to {}: {error}", path.display());
                    }
                    self.advance();
                }
                None if asked.elapsed() >= SHOT_TIMEOUT => {
                    eprintln!(
                        "civil-editor: no screenshot came for {} after {:?}; carrying on",
                        path.display(),
                        SHOT_TIMEOUT
                    );
                    self.advance();
                }
                None => self.shot = Some((path, asked)),
            }
            return self.finished;
        }

        if self.at >= self.steps.len() {
            self.settle += 1;
            if self.settle >= SETTLE_FRAMES {
                self.finished = true;
            }
            return self.finished;
        }

        let action = self.steps[self.at].action.clone();
        let now = raw.time.unwrap_or(self.deadline);
        match action {
            Action::Press(name) => {
                // The control's place in the last drawn frame becomes a
                // plain click, run from the next frame.
                match control::shown_center(&name) {
                    Ok(at) => self.steps[self.at].action = Action::Click { x: at.x, y: at.y },
                    Err(message) => {
                        eprintln!("civil-editor: drive line {}: press {message}", self.steps[self.at].line);
                        self.advance();
                    }
                }
            }
            Action::Click { x, y } => {
                let pos = resolve(ctx, raw, x, y);
                match self.sub {
                    0 => raw.events.push(egui::Event::PointerMoved(pos)),
                    1 => push_button(raw, pos, true),
                    2 => push_button(raw, pos, false),
                    _ => {}
                }
                if self.sub >= 2 {
                    self.advance();
                } else {
                    self.sub += 1;
                }
            }
            Action::Drag { from, to } => {
                let from = resolve(ctx, raw, from.x, from.y);
                let to = resolve(ctx, raw, to.x, to.y);
                let moves = DRAG_MOVES;
                let last_move = 2 + moves; // after the press, before the release
                let release = last_move + 1;
                match self.sub {
                    0 => raw.events.push(egui::Event::PointerMoved(from)),
                    1 => push_button(raw, from, true),
                    sub if sub >= 2 && sub < release => {
                        let t = (sub - 1) as f32 / moves as f32;
                        let pos = from + (to - from) * t;
                        raw.events.push(egui::Event::PointerMoved(pos));
                    }
                    sub if sub == release => push_button(raw, to, false),
                    _ => {}
                }
                if self.sub >= release {
                    self.advance();
                } else {
                    self.sub += 1;
                }
            }
            Action::Type(text) => {
                raw.events.push(egui::Event::Text(text));
                self.advance();
            }
            Action::Key { key, modifiers } => {
                // egui takes the held modifiers from ModifiersChanged, not
                // from the key event alone, so a chord is a short modifier
                // change around the press.
                if self.sub == 0 {
                    raw.events.push(egui::Event::ModifiersChanged(modifiers));
                    raw.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    });
                    self.sub = 1;
                } else {
                    raw.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers,
                    });
                    raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
                    self.advance();
                }
            }
            Action::Wait(seconds) => {
                if self.sub == 0 {
                    self.deadline = now + seconds;
                    self.sub = 1;
                } else if now >= self.deadline {
                    self.advance();
                }
            }
            Action::Scroll { x, y, delta } => {
                let at = resolve(ctx, raw, x, y);
                match self.sub {
                    0 => raw.events.push(egui::Event::PointerMoved(at)),
                    1 => raw.events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, delta),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    }),
                    _ => {}
                }
                if self.sub >= 1 {
                    self.advance();
                } else {
                    self.sub += 1;
                }
            }
            Action::ScrollH { x, y, delta } => {
                let at = resolve(ctx, raw, x, y);
                match self.sub {
                    0 => raw.events.push(egui::Event::PointerMoved(at)),
                    1 => raw.events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(delta, 0.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    }),
                    _ => {}
                }
                if self.sub >= 1 {
                    self.advance();
                } else {
                    self.sub += 1;
                }
            }
            Action::CloseWindow => {
                // The same event the backend gives for the title bar's X;
                // the window decides whether that closes or asks first.
                raw.viewports.entry(raw.viewport_id).or_default().events.push(egui::ViewportEvent::Close);
                self.advance();
            }
            Action::Shot(path) => {
                // A shot may name a folder the run makes first; the write
                // below then has somewhere to put it.
                if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                    if let Err(error) = std::fs::create_dir_all(parent) {
                        eprintln!(
                            "civil-editor: the screenshot folder {} could not be made: {error}",
                            parent.display()
                        );
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                self.shot = Some((path, Instant::now()));
            }
            Action::EmbedViewports => {
                // Child viewports are OS windows of their own, painted
                // outside the main window's framebuffer; embedded, the same
                // UI is a window inside the main one, so this run's shots
                // and clicks reach it. Only a driven run sets this.
                ctx.set_embed_viewports(true);
                self.advance();
            }
        }
        self.finished
    }

    /// Answer a finished live request once the window has settled, then take
    /// the next one. Runs only while no step is under way.
    fn live_pump(&mut self, ctx: &egui::Context) {
        let Some(live) = self.live.as_mut() else { return };
        if let Some(active) = live.active.take() {
            live.settle += 1;
            if live.settle < SETTLE_FRAMES {
                live.active = Some(active);
                ctx.request_repaint();
                return;
            }
            let line = match active.body.get("shot").and_then(|v| v.as_str()) {
                Some(path) if std::path::Path::new(path).is_file() => control::ok(serde_json::json!({"path": path})),
                Some(_) => control::err("the window did not give an image (is it painted?)"),
                None => control::ok(serde_json::json!({})),
            };
            let _ = active.reply.send(line);
        }
        let Ok(request) = live.rx.try_recv() else { return };
        live.settle = 0;
        match control::plan(&request.body, &live.info, ctx) {
            Plan::Reply(line) => {
                let _ = request.reply.send(line);
            }
            Plan::Close => {
                let _ = request.reply.send(control::ok(serde_json::json!({})));
                self.steps.clear();
                self.at = 0;
                self.sub = 0;
                self.steps.push(Step { line: 0, action: Action::CloseWindow });
            }
            Plan::Steps(actions) => {
                live.active = Some(control::Active { reply: request.reply, body: request.body });
                self.steps.clear();
                self.at = 0;
                self.sub = 0;
                self.steps.extend(actions.into_iter().map(|action| Step { line: 0, action }));
            }
            Plan::Shot(path) => {
                // The reply names the file once the image is written.
                let reply = request.reply;
                let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
                let _ = std::fs::remove_file(&path);
                live.active = Some(control::Active {
                    reply,
                    body: serde_json::json!({"shot": path.display().to_string()}),
                });
                self.steps.clear();
                self.at = 0;
                self.sub = 0;
                self.steps.push(Step { line: 0, action: Action::Shot(path) });
            }
        }
    }

    fn advance(&mut self) {
        self.at += 1;
        self.sub = 0;
        self.deadline = 0.0;
    }
}

/// A script coordinate: from the top-left, or from the right or bottom edge
/// when negative. The frame's own screen rect is used where the backend
/// gives one, so the first frame aims at the real window.
fn resolve(ctx: &egui::Context, raw: &egui::RawInput, x: f32, y: f32) -> egui::Pos2 {
    let rect = raw.screen_rect.unwrap_or_else(|| ctx.viewport_rect());
    let x = if x < 0.0 { rect.width() + x } else { x };
    let y = if y < 0.0 { rect.height() + y } else { y };
    rect.min + egui::vec2(x, y)
}

fn push_button(raw: &mut egui::RawInput, pos: egui::Pos2, pressed: bool) {
    raw.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
}

/// The image of a `ViewportCommand::Screenshot` reply, if this frame carries
/// one.
fn screenshot_event(raw: &egui::RawInput) -> Option<std::sync::Arc<egui::ColorImage>> {
    raw.events.iter().find_map(|event| match event {
        egui::Event::Screenshot { image, .. } => Some(image.clone()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use eframe::egui::{pos2, vec2, Rect};

    fn parse(text: &str) -> Script {
        Script::parse(Path::new("/scripts/demo.txt"), text).unwrap()
    }

    #[test]
    fn parses_every_step() {
        let script = parse(
            "\
# a comment
click 10 20
drag 1 2 30 40
type hello world
key enter
key ctrl+shift+z
wait 0.5
scroll 100 200 -120
scrollh 100 200 -80
shot shots/one.ppm
close
",
        );
        assert_eq!(script.steps.len(), 10);
        assert_eq!(script.steps[0].action, Action::Click { x: 10.0, y: 20.0 });
        assert_eq!(
            script.steps[1].action,
            Action::Drag { from: pos2(1.0, 2.0), to: pos2(30.0, 40.0) }
        );
        assert_eq!(script.steps[2].action, Action::Type("hello world".into()));
        assert_eq!(
            script.steps[3].action,
            Action::Key { key: egui::Key::Enter, modifiers: egui::Modifiers::NONE }
        );
        assert_eq!(
            script.steps[4].action,
            Action::Key {
                key: egui::Key::Z,
                modifiers: egui::Modifiers { ctrl: true, command: true, shift: true, ..Default::default() }
            }
        );
        assert_eq!(script.steps[5].action, Action::Wait(0.5));
        assert_eq!(script.steps[6].action, Action::Scroll { x: 100.0, y: 200.0, delta: -120.0 });
        assert_eq!(script.steps[7].action, Action::ScrollH { x: 100.0, y: 200.0, delta: -80.0 });
        assert_eq!(script.steps[8].action, Action::Shot(PathBuf::from("/scripts/shots/one.ppm")));
        assert_eq!(script.steps[9].action, Action::CloseWindow);
    }

    #[test]
    fn press_takes_the_rest_of_the_line_as_the_control_name() {
        let script = parse("press Open subassembly: Lane\npress Delete subassembly…\n");
        assert_eq!(script.steps[0].action, Action::Press("Open subassembly: Lane".into()));
        assert_eq!(script.steps[1].action, Action::Press("Delete subassembly…".into()));
        let error = Script::parse(Path::new("/scripts/s.txt"), "press\n").unwrap_err();
        assert!(error.contains("press needs a control name"), "{error}");
    }

    #[test]
    fn a_close_step_sends_the_windows_own_close_event() {
        let seen = run(
            "close\n",
            |ui, seen| {
                if ui.input(|input| input.viewport().close_requested()) {
                    seen.push("close".to_owned());
                }
            },
            20,
        );
        assert_eq!(seen, ["close"]);
    }

    #[test]
    fn an_embed_step_draws_child_viewports_inside_the_main_window() {
        // eframe starts with viewports as windows of their own; the step
        // turns embedding on for this run only (the driver ticks only with
        // --drive).
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut driver = Driver::new(parse("embed\n"));
        let mut raw = egui::RawInput::default();
        driver.tick(&ctx, &mut raw);
        assert!(ctx.embed_viewports(), "the step embeds child viewports");
        let error = Script::parse(Path::new("/s.txt"), "embed on\n").unwrap_err();
        assert!(error.contains("embed takes no arguments"), "{error}");
    }

    #[test]
    fn a_shot_path_stays_absolute_and_a_type_keeps_its_spaces() {
        let script = Script::parse(Path::new("/scripts/demo.txt"), "type a  b\nshot /tmp/x.ppm\n").unwrap();
        assert_eq!(script.steps[0].action, Action::Type("a  b".into()));
        assert_eq!(script.steps[1].action, Action::Shot(PathBuf::from("/tmp/x.ppm")));
    }

    #[test]
    fn a_bad_step_names_its_line() {
        let error = |text: &str| Script::parse(Path::new("/s.txt"), text).unwrap_err();
        assert!(error("click 1\n").contains("line 1"));
        assert!(error("click 1 x\n").contains("line 1"));
        assert!(error("wait -1\n").contains("line 1"));
        assert!(error("key ctrl+\n").contains("line 1"));
        assert!(error("key blorp\n").contains("line 1"));
        assert!(error("key hyper+z\n").contains("line 1"));
        assert!(error("# nothing\n\n").contains("no steps"));
        assert!(error("fly 10 10\n").contains("unknown step"));
        assert!(error("shot\n").contains("shot needs a path"));
        assert!(error("type\n").contains("type needs the text"));
        assert!(error("scroll 1 2\n").contains("scroll needs X Y DY"));
        assert!(error("drag 1 2 3\n").contains("drag needs X1 Y1 X2 Y2"));
    }

    #[test]
    fn key_names_cover_letters_digits_and_named_keys() {
        assert_eq!(key_by_name("a"), Some(egui::Key::A));
        assert_eq!(key_by_name("5"), Some(egui::Key::Num5));
        assert_eq!(key_by_name("esc"), Some(egui::Key::Escape));
        assert_eq!(key_by_name("return"), Some(egui::Key::Enter));
        assert_eq!(key_by_name("arrowup"), Some(egui::Key::ArrowUp));
        assert_eq!(key_by_name("nope"), None);
    }

    /// SPEC 17o: `key F` is a step the parser takes, as a bare F with no
    /// modifier (the Section Viewer's Fit reads exactly that), in either
    /// case; a chord on F is another key press.
    #[test]
    fn key_f_is_a_bare_f() {
        let script = parse("key F\nkey f\nkey ctrl+f\n");
        let bare = Action::Key { key: egui::Key::F, modifiers: egui::Modifiers::NONE };
        assert_eq!(script.steps[0].action, bare);
        assert_eq!(script.steps[1].action, bare);
        assert_ne!(script.steps[2].action, bare);
    }

    /// The Section Viewer's Fit script (tools/drive/sections-window-fit.txt)
    /// parses, and presses F three times with nothing else typed: on, back,
    /// on again.
    #[test]
    fn the_section_viewer_fit_script_parses_and_presses_f() {
        let script = parse(include_str!("../../../tools/drive/sections-window-fit.txt"));
        let bare = Action::Key { key: egui::Key::F, modifiers: egui::Modifiers::NONE };
        assert_eq!(script.steps.iter().filter(|s| s.action == bare).count(), 3);
        assert!(script.steps.iter().all(|s| !matches!(s.action, Action::Type(_) | Action::Click { .. })), "no field takes the keyboard before F");
        assert_eq!(script.steps.iter().filter(|s| matches!(s.action, Action::Shot(_))).count(), 2);
    }

    /// A driven `key F` reaches the window as the press its Fit shortcut
    /// tests for: F down with no modifier, once.
    #[test]
    fn a_driven_key_f_is_seen_as_f_with_no_modifier() {
        let seen = run(
            "key F\n",
            |ui, seen| {
                if ui.ctx().input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::F)) {
                    seen.push("fit".to_owned());
                }
            },
            30,
        );
        assert_eq!(seen, ["fit"]);
    }

    /// Run a script against a tiny egui app and return what it saw.
    fn run(script: &str, mut ui: impl FnMut(&mut egui::Ui, &mut Vec<String>), frames: usize) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut driver = Driver::new(parse(script));
        let mut seen = Vec::new();
        let mut time = 0.0_f64;
        for _ in 0..frames {
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(time),
                ..Default::default()
            };
            driver.tick(&ctx, &mut raw);
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(raw, |root| ui(root, &mut seen));
            output.textures_delta.clear();
            if driver.finished() {
                break;
            }
        }
        assert!(driver.finished(), "the script did not finish: line {:?}", driver.current_line());
        seen
    }

    #[test]
    fn a_click_presses_a_button() {
        let seen = run(
            "click 30 20\n",
            |ui, seen| {
                if ui
                    .add(egui::Button::new("Press").min_size(vec2(100.0, 40.0)))
                    .clicked()
                {
                    seen.push("clicked".to_owned());
                }
            },
            20,
        );
        assert_eq!(seen, ["clicked"]);
    }

    #[test]
    fn a_negative_coordinate_counts_from_the_right_and_bottom() {
        // The button sits 20 points in from the bottom-right of the 400x300
        // window; a negative click aims at it whatever the window size.
        let seen = run(
            "click -30 -20\n",
            |ui, seen| {
                let rect = Rect::from_min_size(pos2(340.0, 260.0), vec2(40.0, 20.0));
                let response = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    ui.add(egui::Button::new("Corner").min_size(rect.size()))
                });
                if response.inner.clicked() {
                    seen.push("clicked".to_owned());
                }
            },
            20,
        );
        assert_eq!(seen, ["clicked"]);
    }

    #[test]
    fn a_drag_turns_a_drag_value() {
        let mut value = 10.0_f64;
        let ctx = egui::Context::default();
        let mut driver = Driver::new(parse("drag 20 20 80 20\n"));
        let mut time = 0.0_f64;
        for _ in 0..30 {
            if driver.finished() {
                break;
            }
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(time),
                ..Default::default()
            };
            driver.tick(&ctx, &mut raw);
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(raw, |ui| {
                ui.add(egui::DragValue::new(&mut value).speed(1.0));
            });
            output.textures_delta.clear();
        }
        assert!(driver.finished());
        assert!(value > 10.0, "the drag did not change the value: {value}");
    }

    #[test]
    fn typed_text_reaches_an_edit_box() {
        let mut text = String::new();
        let ctx = egui::Context::default();
        let mut driver = Driver::new(parse("click 20 20\ntype 104.5\nkey enter\n"));
        let mut time = 0.0_f64;
        for _ in 0..20 {
            if driver.finished() {
                break;
            }
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(time),
                ..Default::default()
            };
            driver.tick(&ctx, &mut raw);
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(raw, |ui| {
                ui.add(egui::TextEdit::singleline(&mut text));
            });
            output.textures_delta.clear();
        }
        assert!(driver.finished());
        assert_eq!(text, "104.5");
    }

    #[test]
    fn a_wait_holds_the_script_until_the_time_passes() {
        let script = parse("wait 0.5\nclick 30 20\n");
        let ctx = egui::Context::default();
        let mut driver = Driver::new(script);
        let mut time = 0.0_f64;
        let mut clicked_before = false;
        for frame in 0..40 {
            let mut raw = egui::RawInput { time: Some(time), ..Default::default() };
            driver.tick(&ctx, &mut raw);
            if frame < 30 && raw.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_))) {
                clicked_before = true;
            }
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(raw, |_| {});
            output.textures_delta.clear();
            if driver.finished() {
                break;
            }
        }
        assert!(!clicked_before, "the click came before the wait was over");
        assert!(driver.finished());
    }

    #[test]
    fn a_shot_asks_for_the_window_image_and_writes_it() {
        let dir = civil_engine::test_support::TempDir::new("editor-drive-shot");
        let path = dir.join("one.ppm");
        let script = Script::parse(Path::new("/scripts/demo.txt"), &format!("wait 0.1\nshot {}\n", path.display())).unwrap();
        let ctx = egui::Context::default();
        let mut driver = Driver::new(script);
        let mut time = 0.0_f64;
        let mut requested = false;
        for _ in 0..30 {
            if driver.finished() {
                break;
            }
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw.clone(), |_| {});
            output.textures_delta.clear();
            if !requested {
                // The test context has no backend, so answer the screenshot
                // request the way eframe does: an image event on a later frame.
                requested = output.viewport_output.values().any(|viewport| {
                    viewport.commands.iter().any(|command| matches!(command, egui::ViewportCommand::Screenshot(_)))
                });
            }
            if requested {
                raw.events.push(egui::Event::Screenshot {
                    viewport_id: egui::ViewportId::ROOT,
                    user_data: egui::UserData::default(),
                    image: std::sync::Arc::new(egui::ColorImage::new(
                        [2, 1],
                        vec![egui::Color32::from_rgb(1, 2, 3), egui::Color32::from_rgb(4, 5, 6)],
                    )),
                });
            }
            driver.tick(&ctx, &mut raw);
            time += 1.0 / 60.0;
        }
        assert!(driver.finished());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..11], b"P6\n2 1\n255\n");
        assert_eq!(&bytes[11..], &[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn scroll_turns_the_wheel_without_clicking() {
        let seen = run(
            "scroll 30 20 -120\n",
            |ui, seen| {
                let response = ui.allocate_response(vec2(200.0, 100.0), egui::Sense::click());
                if response.clicked() {
                    seen.push("clicked".to_owned());
                }
                ui.input(|input| {
                    if input.smooth_scroll_delta().y != 0.0 {
                        seen.push(format!("scroll {:.0}", input.smooth_scroll_delta().y));
                    }
                });
            },
            20,
        );
        assert!(seen.iter().any(|line| line.starts_with("scroll -")), "{seen:?}");
        assert!(!seen.iter().any(|line| line == "clicked"));
    }
}
