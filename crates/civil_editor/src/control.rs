// SPDX-License-Identifier: GPL-3.0-only
//! The live control channel's window side (design: `docs/editor-control-design.md`).
//!
//! Off unless `CIVIL_EDITOR_CONTROL=1` is in the environment at start. Then
//! a window opens a private Unix socket with a token, and a client (the
//! `civil-editor --mcp` server) can list the window's named controls and
//! tables, and send clicks, keys and typed text the same way `--drive`
//! does. Nothing here writes to a project: every change is an ordinary
//! click, so it goes through the window's own Undo and Save review.
//!
//! Two parts:
//! * the **registry** ([`seen`], [`table`]): a window calls it where it draws
//!   a control, and it keeps what the last whole frame showed. Without the
//!   channel each call is one atomic read.
//! * the **channel** ([`Live`]): a listener thread that queues requests; the
//!   window's `raw_input_hook` (through [`crate::drive::Driver`]) answers
//!   them in frame order.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
#[cfg(unix)]
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use serde_json::{json, Value};

/// The environment variable that turns the channel on.
pub const ENV: &str = "CIVIL_EDITOR_CONTROL";
/// Where the socket and info files go instead of the default (tests, and a
/// run that wants its own folder).
pub const DIR_ENV: &str = "CIVIL_EDITOR_CONTROL_DIR";
/// How long a client waits for a reply before giving up.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

static ENABLED: AtomicBool = AtomicBool::new(false);

/// True once a live channel is running in this process.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Turn the registry on without a channel, for a `--drive` script whose
/// `press` steps find controls by name.
pub fn enable_registry() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// The middle of the control the last whole frame drew as `name`, or why it
/// cannot be pressed (missing, disabled, or scrolled out of view).
pub fn shown_center(name: &str) -> Result<egui::Pos2, String> {
    match shown_control(name) {
        Err(message) => Err(message),
        Ok(c) if !c.enabled => Err(format!("'{name}' is disabled")),
        Ok(c) if !c.visible => Err(format!("'{name}' is scrolled out of view")),
        Ok(c) => Ok(c.rect.center()),
    }
}

/// True when the environment asks for the channel.
pub fn wanted() -> bool {
    std::env::var(ENV).is_ok_and(|value| value == "1")
}

/// What kind of control a registry entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Button,
    Field,
    Tab,
    /// A drawing area (the plan or profile canvas), to click at a point.
    Canvas,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Button => "button",
            Kind::Field => "field",
            Kind::Tab => "tab",
            Kind::Canvas => "canvas",
        }
    }
}

/// One control the last frame showed.
#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    pub name: String,
    pub kind: Kind,
    /// egui points from the window's top-left.
    pub rect: egui::Rect,
    pub enabled: bool,
    /// False when the control is scrolled or clipped out of view.
    pub visible: bool,
    pub value: Option<String>,
}

impl Control {
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "kind": self.kind.name(),
            "rect": [self.rect.min.x, self.rect.min.y, self.rect.max.x, self.rect.max.y],
            "enabled": self.enabled,
            "visible": self.visible,
            "value": self.value,
        })
    }
}

/// A table the window drew: its headings and the rows as text.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub name: String,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Default)]
struct Frame {
    controls: Vec<Control>,
    tables: Vec<Table>,
}

#[derive(Debug, Default)]
struct Registry {
    /// Being filled by the frame in progress.
    next: Frame,
    /// What the last whole frame showed.
    shown: Frame,
}

#[cfg(not(test))]
fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: std::sync::OnceLock<Mutex<Registry>> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

/// Under test each thread has its own registry: once one test turns the
/// registry on, other tests drawing at the same time would otherwise add
/// their controls to its frame.
#[cfg(test)]
fn registry() -> &'static Mutex<Registry> {
    thread_local! {
        static REGISTRY: &'static Mutex<Registry> = Box::leak(Box::new(Mutex::new(Registry::default())));
    }
    REGISTRY.with(|r| *r)
}

/// Note a control drawn this frame and hand its response back, so a call
/// site wraps the widget: `control::seen(ui.button("Save"), "Save", Kind::Button)`.
pub fn seen(response: egui::Response, name: &str, kind: Kind) -> egui::Response {
    if enabled() {
        note(&response, name, kind, None);
    }
    response
}

/// `response.named("Name")` is [`seen`] as a method, for a button inside a
/// chain such as `ui.button("Cancel").named("Close ask: Cancel").clicked()`.
pub trait Named {
    fn named(self, name: &str) -> Self;
}

impl Named for egui::Response {
    fn named(self, name: &str) -> Self {
        seen(self, name, Kind::Button)
    }
}

/// As [`seen`], for a control that has a current value (a field's text, a
/// checkbox's state, a combo's pick).
pub fn seen_value(response: egui::Response, name: &str, kind: Kind, value: impl FnOnce() -> String) -> egui::Response {
    if enabled() {
        note(&response, name, kind, Some(value()));
    }
    response
}

fn note(response: &egui::Response, name: &str, kind: Kind, value: Option<String>) {
    let mut registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let same = registry.next.controls.iter().filter(|c| c.name == name || c.name.starts_with(&format!("{name} #"))).count();
    let name = if same == 0 { name.to_owned() } else { format!("{name} #{}", same + 1) };
    let visible = response.interact_rect.is_positive();
    registry.next.controls.push(Control {
        name,
        kind,
        rect: response.rect,
        enabled: response.enabled(),
        visible,
        value,
    });
}

/// Note a table drawn this frame. `rows` is only built when the channel is
/// on, so a normal run pays one atomic read.
pub fn table(name: &str, header: &[&str], rows: impl FnOnce() -> Vec<Vec<String>>) {
    if !enabled() {
        return;
    }
    let table = Table {
        name: name.to_owned(),
        header: header.iter().map(|h| (*h).to_owned()).collect(),
        rows: rows(),
    };
    let mut registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry.next.tables.retain(|t| t.name != table.name);
    registry.next.tables.push(table);
}

/// Called once per frame, before the frame draws: what the frame that just
/// ended showed becomes the answer to `controls` and `table`.
fn begin_frame() {
    let mut registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let next = std::mem::take(&mut registry.next);
    // A frame that drew nothing (an idle repaint with no window) keeps the
    // last real one.
    if !next.controls.is_empty() || !next.tables.is_empty() {
        registry.shown = next;
    }
}

fn shown_control(name: &str) -> Result<Control, String> {
    let registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry
        .shown
        .controls
        .iter()
        .find(|c| c.name == name)
        .cloned()
        .ok_or_else(|| {
            let names: Vec<&str> = registry.shown.controls.iter().map(|c| c.name.as_str()).collect();
            format!("no control named '{name}'; the window shows: {}", names.join(", "))
        })
}

// ---------------------------------------------------------------- channel

/// What a window says about itself in its info file.
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub title: String,
    /// profile, both, plan, tangent, restore, super, drainage, composer.
    pub kind: String,
    pub project: String,
}

/// A request waiting for the window, and where its reply goes.
pub struct Request {
    pub body: Value,
    pub reply: Sender<String>,
}

/// An input request being carried out: the reply goes out once the window
/// has settled.
pub struct Active {
    pub reply: Sender<String>,
    pub body: Value,
}

/// The window side of a live channel, owned by the window's driver.
pub struct Live {
    pub rx: Receiver<Request>,
    pub active: Option<Active>,
    pub settle: u32,
    pub info: WindowInfo,
    ctx_slot: Arc<Mutex<Option<egui::Context>>>,
    files: Vec<PathBuf>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live").field("info", &self.info).finish()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The folder the sockets and info files live in.
pub fn control_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DIR_ENV).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(runtime).join("civil-editor");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".cache").join("civil-editor")
}

#[cfg(unix)]
fn make_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Start the channel only when `wanted`; otherwise nothing is made, not
/// even the folder.
pub fn start_if(wanted: bool, dir: &Path, info: WindowInfo) -> Result<Option<Live>, String> {
    if wanted { Live::start(dir, info).map(Some) } else { Ok(None) }
}

impl Live {
    /// Open the channel for this window in `dir`: a 0700 folder holding
    /// `<pid>.sock` and `<pid>.json` (both 0600). Turns the registry on.
    /// The channel is a Unix socket; on Windows the window runs without it
    /// (it only serves the agent tools, never the user).
    #[cfg(not(unix))]
    pub fn start(_dir: &Path, _info: WindowInfo) -> Result<Self, String> {
        Err("the control channel is not available on Windows".into())
    }

    #[cfg(unix)]
    pub fn start(dir: &Path, info: WindowInfo) -> Result<Self, String> {
        let fail = |what: &str, error: std::io::Error| format!("the control channel could not {what}: {error}");
        std::fs::create_dir_all(dir).map_err(|e| fail("make its folder", e))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| fail("lock its folder", e))?;
        let pid = std::process::id();
        let sock = dir.join(format!("{pid}.sock"));
        let json_path = dir.join(format!("{pid}.json"));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).map_err(|e| fail("open its socket", e))?;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)).map_err(|e| fail("lock its socket", e))?;
        let token = make_token().map_err(|e| fail("make a token", e))?;
        let file = json!({
            "pid": pid, "title": info.title, "kind": info.kind, "project": info.project, "token": token,
        });
        std::fs::write(&json_path, file.to_string()).map_err(|e| fail("write its info file", e))?;
        std::fs::set_permissions(&json_path, std::fs::Permissions::from_mode(0o600)).map_err(|e| fail("lock its info file", e))?;

        let (tx, rx) = mpsc::channel::<Request>();
        let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
        let slot = ctx_slot.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                let slot = slot.clone();
                let token = token.clone();
                std::thread::spawn(move || serve_connection(stream, &token, &tx, &slot));
            }
        });
        ENABLED.store(true, Ordering::Relaxed);
        Ok(Self { rx, active: None, settle: 0, info, ctx_slot, files: vec![sock, json_path] })
    }

    /// Remember the window's context, so the listener can wake it.
    pub fn set_ctx(&self, ctx: &egui::Context) {
        let mut slot = self.ctx_slot.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = Some(ctx.clone());
        }
    }
}

/// One client connection: a line in, a line out. A line without the right
/// token closes the connection before anything is read from the window.
#[cfg(unix)]
fn serve_connection(stream: UnixStream, token: &str, tx: &Sender<Request>, slot: &Arc<Mutex<Option<egui::Context>>>) {
    let Ok(writer) = stream.try_clone() else { return };
    let mut writer = writer;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        let Ok(mut body) = serde_json::from_str::<Value>(&line) else { return };
        if !token_ok(&body, token) {
            return;
        }
        if let Some(map) = body.as_object_mut() {
            map.remove("token");
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx.send(Request { body, reply: reply_tx }).is_err() {
            return;
        }
        if let Some(ctx) = slot.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            ctx.request_repaint();
        }
        let reply = reply_rx
            .recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|_| json!({"ok": false, "error": "the window did not answer in time"}).to_string());
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
    }
}

/// True when `body` carries `token`. Compared without stopping at the first
/// difference.
pub fn token_ok(body: &Value, token: &str) -> bool {
    let given = body.get("token").and_then(Value::as_str).unwrap_or("");
    if given.len() != token.len() {
        return false;
    }
    given.bytes().zip(token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

pub fn ok(extra: Value) -> String {
    let mut map = match extra {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    map.insert("ok".to_owned(), Value::Bool(true));
    Value::Object(map).to_string()
}

pub fn err(message: impl Into<String>) -> String {
    json!({"ok": false, "error": message.into()}).to_string()
}

/// What a request becomes: answered at once, or input steps to run first.
pub enum Plan {
    Reply(String),
    /// Run these steps, then answer with `then` once the window settles.
    Steps(Vec<crate::drive::Action>),
    /// Run these steps, then answer with the screenshot at the path.
    Shot(PathBuf),
    /// Answer now, and the window's own close goes out.
    Close,
}

/// Decide what one request does. Reads (`info`, `controls`, `table`) answer
/// from the last whole frame; the rest become the `--drive` actions.
pub fn plan(body: &Value, info: &WindowInfo, ctx: &egui::Context) -> Plan {
    let op = body.get("op").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| body.get(key).and_then(Value::as_str);
    let num = |key: &str| body.get(key).and_then(Value::as_f64).map(|v| v as f32);
    let registry_guard = || registry().lock().unwrap_or_else(|p| p.into_inner());
    match op {
        "info" => {
            let rect = ctx.content_rect();
            Plan::Reply(ok(json!({
                "pid": std::process::id(), "title": info.title, "kind": info.kind, "project": info.project,
                "size": [rect.width(), rect.height()],
            })))
        }
        "controls" => {
            let guard = registry_guard();
            let controls: Vec<Value> = guard.shown.controls.iter().map(Control::to_json).collect();
            let tables: Vec<&str> = guard.shown.tables.iter().map(|t| t.name.as_str()).collect();
            Plan::Reply(ok(json!({"controls": controls, "tables": tables})))
        }
        "table" => {
            let guard = registry_guard();
            let found = match text("name") {
                Some(name) => guard.shown.tables.iter().find(|t| t.name == name),
                None => guard.shown.tables.first(),
            };
            match found {
                Some(t) => Plan::Reply(ok(json!({"name": t.name, "header": t.header, "rows": t.rows}))),
                None => {
                    let names: Vec<&str> = guard.shown.tables.iter().map(|t| t.name.as_str()).collect();
                    Plan::Reply(err(format!("no such table; the window shows: {}", names.join(", "))))
                }
            }
        }
        "press" => {
            let Some(name) = text("name") else { return Plan::Reply(err("press needs a name")) };
            match shown_control(name) {
                Err(message) => Plan::Reply(err(message)),
                Ok(c) if !c.enabled => Plan::Reply(err(format!("'{name}' is disabled"))),
                Ok(c) if !c.visible => Plan::Reply(err(format!("'{name}' is scrolled out of view"))),
                Ok(c) => {
                    let at = c.rect.center();
                    Plan::Steps(vec![crate::drive::Action::Click { x: at.x, y: at.y }])
                }
            }
        }
        "click" => match (num("x"), num("y")) {
            (Some(x), Some(y)) => Plan::Steps(vec![crate::drive::Action::Click { x, y }]),
            _ => Plan::Reply(err("click needs x and y")),
        },
        "click_in" => {
            // A point inside a named control (a canvas), as fractions of its
            // width and height from the top-left.
            let Some(name) = text("name") else { return Plan::Reply(err("click_in needs a name")) };
            let (fx, fy) = (num("fx").unwrap_or(0.5), num("fy").unwrap_or(0.5));
            match shown_control(name) {
                Err(message) => Plan::Reply(err(message)),
                Ok(c) => {
                    let x = c.rect.min.x + c.rect.width() * fx.clamp(0.0, 1.0);
                    let y = c.rect.min.y + c.rect.height() * fy.clamp(0.0, 1.0);
                    Plan::Steps(vec![crate::drive::Action::Click { x, y }])
                }
            }
        }
        "drag" => match (num("x1"), num("y1"), num("x2"), num("y2")) {
            (Some(x1), Some(y1), Some(x2), Some(y2)) => Plan::Steps(vec![crate::drive::Action::Drag {
                from: egui::pos2(x1, y1),
                to: egui::pos2(x2, y2),
            }]),
            _ => Plan::Reply(err("drag needs x1 y1 x2 y2")),
        },
        "type" => match text("text") {
            Some(t) => Plan::Steps(vec![crate::drive::Action::Type(t.to_owned())]),
            None => Plan::Reply(err("type needs text")),
        },
        "key" => match text("key") {
            Some(k) => match crate::drive::parse_key_chord(k) {
                Ok((key, modifiers)) => Plan::Steps(vec![crate::drive::Action::Key { key, modifiers }]),
                Err(message) => Plan::Reply(err(message)),
            },
            None => Plan::Reply(err("key needs a key like ctrl+z or enter")),
        },
        "scroll" => match (num("x"), num("y"), num("dy")) {
            (Some(x), Some(y), Some(delta)) => Plan::Steps(vec![crate::drive::Action::Scroll { x, y, delta }]),
            _ => Plan::Reply(err("scroll needs x y dy")),
        },
        "set" => {
            // Click the field, select all, type, Enter: the keyboard path a
            // person takes.
            let (Some(name), Some(value)) = (text("name"), text("text")) else {
                return Plan::Reply(err("set needs a name and text"));
            };
            match shown_control(name) {
                Err(message) => Plan::Reply(err(message)),
                Ok(c) if !c.enabled => Plan::Reply(err(format!("'{name}' is disabled"))),
                Ok(c) => {
                    let at = c.rect.center();
                    let all = egui::Modifiers { command: true, ctrl: true, ..Default::default() };
                    Plan::Steps(vec![
                        crate::drive::Action::Click { x: at.x, y: at.y },
                        crate::drive::Action::Click { x: at.x, y: at.y },
                        crate::drive::Action::Key { key: egui::Key::A, modifiers: all },
                        crate::drive::Action::Type(value.to_owned()),
                        crate::drive::Action::Key { key: egui::Key::Enter, modifiers: egui::Modifiers::NONE },
                    ])
                }
            }
        }
        "screenshot" => {
            let dir = control_dir();
            let path = dir.join(format!("{}-shot.png", std::process::id()));
            Plan::Shot(path)
        }
        "close" => Plan::Close,
        other => Plan::Reply(err(format!("unknown op '{other}'"))),
    }
}

/// Per-frame entry from the driver: roll the registry over.
pub fn frame_start() {
    begin_frame();
}

/// Test seam: put a control in the shown frame as a drawn frame would.
#[cfg(test)]
pub fn test_show(controls: Vec<Control>, tables: Vec<Table>) {
    let mut registry = registry().lock().unwrap();
    registry.shown = Frame { controls, tables };
}

/// Test seam: every control the last whole frame drew.
#[cfg(test)]
pub fn test_shown_controls() -> Vec<Control> {
    registry().lock().unwrap().shown.controls.clone()
}

/// Test seam: every table the last whole frame drew.
#[cfg(test)]
pub fn test_shown_tables() -> Vec<Table> {
    registry().lock().unwrap().shown.tables.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_must_match_exactly() {
        let body = json!({"token": "abc123", "op": "info"});
        assert!(token_ok(&body, "abc123"));
        assert!(!token_ok(&body, "abc124"));
        assert!(!token_ok(&body, "abc12"));
        assert!(!token_ok(&json!({"op": "info"}), "abc123"));
        assert!(!token_ok(&json!({"token": 5}), "5"));
    }

    #[test]
    fn replies_are_one_line_with_an_ok_flag() {
        let line = ok(json!({"n": 2}));
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["n"], 2);
        let v: Value = serde_json::from_str(&err("no")).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"], "no");
    }

    #[test]
    fn a_frame_registers_names_and_a_duplicate_gets_a_number() {
        ENABLED.store(true, Ordering::Relaxed);
        let ctx = egui::Context::default();
        let run = |ctx: &egui::Context| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                seen(ui.button("Go"), "Go", Kind::Button);
                seen(ui.button("Go"), "Go", Kind::Button);
                seen_value(ui.add_enabled(false, egui::Button::new("Off")), "Off", Kind::Button, || "x".to_owned());
                table("T", &["a", "b"], || vec![vec!["1".to_owned(), "2".to_owned()]]);
            });
            output.textures_delta.clear();
        };
        run(&ctx);
        begin_frame();
        let go2 = shown_control("Go #2").unwrap();
        assert_eq!(go2.kind, Kind::Button);
        assert!(shown_control("Go").is_ok());
        let off = shown_control("Off").unwrap();
        assert!(!off.enabled);
        assert_eq!(off.value.as_deref(), Some("x"));
        let err = shown_control("Nope").unwrap_err();
        assert!(err.contains("Go #2"), "the refusal lists the real names: {err}");
        // A frame that drew nothing keeps the last real one.
        begin_frame();
        assert!(shown_control("Go").is_ok());
        let plan_table = plan(&json!({"op": "table", "name": "T"}), &WindowInfo { title: "t".into(), kind: "k".into(), project: "p".into() }, &ctx);
        match plan_table {
            Plan::Reply(line) => assert!(line.contains("\"rows\":[[\"1\",\"2\"]]"), "{line}"),
            _ => panic!("a table read answers at once"),
        }
    }

    #[test]
    fn off_by_default_nothing_is_made() {
        let dir = civil_engine::test_support::TempDir::new("control-off");
        let folder = dir.join("never");
        let info = WindowInfo { title: "T".into(), kind: "profile".into(), project: "P".into() };
        assert!(start_if(false, &folder, info).unwrap().is_none());
        assert!(!folder.exists(), "no folder, so no socket");
    }

    #[cfg(unix)]
    #[test]
    fn the_channel_needs_the_right_token_and_answers_a_line() {
        let dir = civil_engine::test_support::TempDir::new("control-sock");
        let info = WindowInfo { title: "T".into(), kind: "profile".into(), project: "P".into() };
        let live = Live::start(&dir.join("c"), info).unwrap();
        let sock = dir.join("c").join(format!("{}.sock", std::process::id()));
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("c").join(format!("{}.json", std::process::id()))).unwrap())
                .unwrap();
        let token = file["token"].as_str().unwrap().to_owned();
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(dir.join("c")).unwrap().permissions().mode() & 0o777, 0o700);

        // A wrong token: the connection closes with no reply and nothing queued.
        let mut bad = UnixStream::connect(&sock).unwrap();
        writeln!(bad, "{}", json!({"token": "nope", "op": "info"})).unwrap();
        let mut got = String::new();
        BufReader::new(&bad).read_line(&mut got).unwrap();
        assert!(got.is_empty(), "no reply to a bad token: {got}");
        assert!(live.rx.try_recv().is_err());

        // The right token queues the request; the reply goes back as a line.
        let mut good = UnixStream::connect(&sock).unwrap();
        writeln!(good, "{}", json!({"token": token, "op": "info"})).unwrap();
        let request = live.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(request.body["op"], "info");
        assert!(request.body.get("token").is_none(), "the token is not passed on");
        request.reply.send(ok(json!({}))).unwrap();
        let mut got = String::new();
        BufReader::new(&good).read_line(&mut got).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&got).unwrap()["ok"], true);

        drop(live);
        assert!(!sock.exists(), "the socket goes with the window");
    }
}
