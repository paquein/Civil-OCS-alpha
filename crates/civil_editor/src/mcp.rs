// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --mcp`: a stdio MCP server that lets an AI client operate
//! civil-editor windows by control name (design: `docs/editor-control-design.md`).
//!
//! It talks JSON-RPC, one message per line, on stdin and stdout, and to each
//! window over the private socket the window opened because it was started
//! with `CIVIL_EDITOR_CONTROL=1`. It never reads the desktop: pictures are
//! the window's own framebuffer. There is no "save now" tool; `press "Save"`
//! opens the Save review, and the review's own button is pressed by name.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
use std::io::{BufRead as _, BufReader, Write as _};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::control;

/// How long `open` waits for the new window's socket.
const OPEN_TIMEOUT: Duration = Duration::from_secs(25);

/// The windows this server started with `open`. When the client's stdin
/// ends they are closed, so a client that goes away leaves nothing behind.
static OPENED: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn track(child: Child) {
    OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(child);
}

/// Stop every window this server opened (unsaved edits in them are dropped:
/// control mode runs on project copies) and wait for each to go.
fn close_opened() {
    let mut opened = OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for mut child in opened.drain(..) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// A live window found in the control folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub pid: u32,
    pub title: String,
    pub kind: String,
    pub project: String,
    pub token: String,
    pub socket: PathBuf,
}

impl Window {
    fn summary(&self) -> Value {
        json!({"pid": self.pid, "title": self.title, "kind": self.kind, "project": self.project})
    }
}

/// The windows whose info file is in `dir` and whose process is alive; the
/// files of dead ones are removed.
pub fn list_windows(dir: &std::path::Path) -> Vec<Window> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut windows = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(pid) = v["pid"].as_u64().map(|p| p as u32) else { continue };
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("sock"));
            continue;
        }
        windows.push(Window {
            pid,
            title: v["title"].as_str().unwrap_or("").to_owned(),
            kind: v["kind"].as_str().unwrap_or("").to_owned(),
            project: v["project"].as_str().unwrap_or("").to_owned(),
            token: v["token"].as_str().unwrap_or("").to_owned(),
            socket: path.with_extension("sock"),
        });
    }
    windows.sort_by_key(|w| w.pid);
    windows
}

/// Send one request to a window and read its one-line reply.
#[cfg(not(unix))]
fn ask(_window: &Window, _body: Value) -> Result<Value, String> {
    Err("the window control channel is not available on Windows".into())
}

/// Send one request to a window and read its one-line reply.
#[cfg(unix)]
fn ask(window: &Window, mut body: Value) -> Result<Value, String> {
    let stream = UnixStream::connect(&window.socket)
        .map_err(|e| format!("window {} did not accept a connection: {e}", window.pid))?;
    stream.set_read_timeout(Some(control::REPLY_TIMEOUT + Duration::from_secs(5))).ok();
    body["token"] = Value::String(window.token.clone());
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    writeln!(writer, "{body}").map_err(|e| format!("window {} closed: {e}", window.pid))?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| format!("window {} did not answer: {e}", window.pid))?;
    if line.is_empty() {
        return Err(format!("window {} closed the connection", window.pid));
    }
    let reply: Value = serde_json::from_str(&line).map_err(|e| format!("window {} sent a bad reply: {e}", window.pid))?;
    if reply["ok"] == true {
        Ok(reply)
    } else {
        Err(reply["error"].as_str().unwrap_or("the window refused").to_owned())
    }
}

/// The window an `args` object names (`window` = pid), or the only one.
fn pick(dir: &std::path::Path, args: &Value) -> Result<Window, String> {
    let windows = list_windows(dir);
    match args.get("window").and_then(Value::as_u64) {
        Some(pid) => windows
            .into_iter()
            .find(|w| u64::from(w.pid) == pid)
            .ok_or_else(|| format!("no window with pid {pid}; use the windows tool")),
        None => match windows.len() {
            0 => Err("no control window is open; start one with the open tool (the server needs CIVIL_EDITOR_CONTROL=1)".to_owned()),
            1 => Ok(windows.into_iter().next().unwrap()),
            _ => Err("several windows are open; give window = a pid from the windows tool".to_owned()),
        },
    }
}

fn open_window(dir: &std::path::Path, args: &Value) -> Result<Window, String> {
    if !control::wanted() {
        return Err(format!("windows can be opened only when {} = 1 is set for this server", control::ENV));
    }
    let kind = args["kind"].as_str().ok_or("open needs kind: profile, both, plan, super, drainage, section or composer")?;
    let project = args["project"].as_str().ok_or("open needs project (the project folder)")?;
    let alignment = args["alignment"].as_str();
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    match kind {
        "profile" | "both" | "plan" => {
            let alignment = alignment.ok_or("open needs alignment for profile, both and plan")?;
            cmd.arg(project).arg(alignment);
            match kind {
                "profile" => cmd.arg("--profile"),
                "both" => cmd.arg("--both"),
                _ => &mut cmd,
            };
        }
        "super" | "drainage" => {
            cmd.arg(if kind == "super" { "--superelevation" } else { "--drainage" }).arg("--project").arg(project);
            if let Some(a) = alignment {
                cmd.arg("--open").arg(a);
            }
        }
        "section" => {
            let alignment = alignment.ok_or("open needs alignment for section")?;
            cmd.arg("--sections").arg("--project").arg(project).arg("--open").arg(alignment);
        }
        "composer" => {
            cmd.arg("--composer").arg("--project").arg(project);
            if let Some(library) = args["library"].as_str() {
                cmd.arg("--library").arg(library);
            }
        }
        other => return Err(format!("'{other}' is not a window kind")),
    }
    if let Some(size) = args["size"].as_str() {
        cmd.arg("--size").arg(size);
    }
    // The window's output must not mix with this server's protocol lines.
    let mut child = cmd
        .env(control::ENV, "1")
        .env(control::DIR_ENV, dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("the window could not start: {e}"))?;
    let pid = child.id();
    let started = Instant::now();
    loop {
        if let Some(window) = list_windows(dir).into_iter().find(|w| w.pid == pid) {
            if window.socket.exists() {
                track(child);
                return Ok(window);
            }
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("the window exited at start ({status}); see this server's stderr"));
        }
        if started.elapsed() > OPEN_TIMEOUT {
            let _ = child.kill();
            return Err("the window did not open its control channel in time".to_owned());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn tool_list() -> Value {
    let win = json!({"type": "integer", "description": "pid of the window, from the windows tool; optional when only one is open"});
    let name = json!({"type": "string", "description": "the control's visible name, as controls lists it"});
    let tool = |n: &str, d: &str, props: Value, req: &[&str]| {
        let mut props = props;
        props["window"] = win.clone();
        json!({"name": n, "description": d, "inputSchema": {"type": "object", "properties": props, "required": req}})
    };
    json!([
        {"name": "windows", "description": "List the open civil-editor windows that have a control channel.",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "open", "description": "Start a window (needs CIVIL_EDITOR_CONTROL=1 for this server). kind: profile, both, plan, super, drainage, section, composer.",
         "inputSchema": {"type": "object", "properties": {
            "kind": {"type": "string"}, "project": {"type": "string", "description": "project folder"},
            "library": {"type": "string", "description": "composer only: the library folder (default: the user's)"},
            "alignment": {"type": "string"}, "size": {"type": "string", "description": "WxH, e.g. 1600x900"}},
          "required": ["kind", "project"]}},
        tool("screenshot", "The window's own picture (never the desktop).", json!({}), &[]),
        tool("controls", "Named controls now on screen: name, kind, rect (x0,y0,x1,y1 in points), enabled, visible, value; and the tables.", json!({}), &[]),
        tool("table", "Rows of a named table as text (omit name for the first).", json!({"name": name}), &[]),
        tool("press", "Click a control's centre by its name.", json!({"name": name}), &["name"]),
        tool("click", "Click a point (points from the window's top-left).", json!({"x": {"type": "number"}, "y": {"type": "number"}}), &["x", "y"]),
        tool("click_in", "Click a point inside a named control (e.g. the profile canvas), as fractions fx, fy of its width and height.",
             json!({"name": name, "fx": {"type": "number"}, "fy": {"type": "number"}}), &["name"]),
        tool("drag", "Drag from one point to another.",
             json!({"x1": {"type": "number"}, "y1": {"type": "number"}, "x2": {"type": "number"}, "y2": {"type": "number"}}), &["x1", "y1", "x2", "y2"]),
        tool("type", "Type text into the focused field.", json!({"text": {"type": "string"}}), &["text"]),
        tool("key", "Press a key or chord such as enter, escape or ctrl+z.", json!({"key": {"type": "string"}}), &["key"]),
        tool("scroll", "Turn the wheel at a point (negative dy scrolls down).",
             json!({"x": {"type": "number"}, "y": {"type": "number"}, "dy": {"type": "number"}}), &["x", "y", "dy"]),
        tool("set", "Put text in a named field: click, select all, type, Enter.", json!({"name": name, "text": {"type": "string"}}), &["name", "text"]),
        tool("close", "The window's own close (it may ask about unsaved edits first; answer by pressing its buttons).", json!({}), &[])
    ])
}

fn text_result(value: &Value) -> Value {
    json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(value).unwrap_or_default()}]})
}

fn error_result(message: &str) -> Value {
    json!({"isError": true, "content": [{"type": "text", "text": message}]})
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Run one tool call; the result is the MCP `tools/call` result object.
pub fn call_tool(dir: &std::path::Path, name: &str, args: &Value) -> Value {
    let result = (|| -> Result<Value, String> {
        match name {
            "windows" => {
                let windows: Vec<Value> = list_windows(dir).iter().map(Window::summary).collect();
                Ok(text_result(&json!({"windows": windows})))
            }
            "open" => {
                let window = open_window(dir, args)?;
                Ok(text_result(&window.summary()))
            }
            "screenshot" => {
                let window = pick(dir, args)?;
                let reply = ask(&window, json!({"op": "screenshot"}))?;
                let path = reply["path"].as_str().ok_or("the window gave no picture")?;
                let bytes = std::fs::read(path).map_err(|e| format!("the picture could not be read: {e}"))?;
                Ok(json!({"content": [{"type": "image", "data": base64(&bytes), "mimeType": "image/png"}]}))
            }
            "controls" | "table" | "press" | "click" | "click_in" | "drag" | "type" | "key" | "scroll" | "set" | "close" => {
                let window = pick(dir, args)?;
                let mut body = args.clone();
                body["op"] = Value::String(name.to_owned());
                let reply = ask(&window, body)?;
                Ok(text_result(&reply))
            }
            other => Err(format!("unknown tool '{other}'")),
        }
    })();
    result.unwrap_or_else(|message| error_result(&message))
}

/// Answer one JSON-RPC message; `None` for a notification.
pub fn handle(dir: &std::path::Path, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "civil-editor", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_list()}),
        "tools/call" => {
            let params = &message["params"];
            call_tool(dir, params["name"].as_str().unwrap_or(""), &params["arguments"])
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("method '{other}' is not supported")},
            }));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// The `--mcp` entry: serve until stdin closes.
pub fn serve() -> ExitCode {
    let dir = control::control_dir();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(&dir, &message),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
        };
        if let Some(reply) = reply {
            if writeln!(stdout, "{reply}").and_then(|()| stdout.flush()).is_err() {
                break;
            }
        }
    }
    close_opened();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn initialize_and_list_answer_and_a_notification_does_not() {
        let dir = std::path::Path::new("/nonexistent-civil");
        let init = handle(dir, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(handle(dir, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let list = handle(dir, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for want in ["windows", "open", "screenshot", "controls", "table", "press", "click", "close"] {
            assert!(names.contains(&want), "{want} missing");
        }
        assert!(!names.iter().any(|n| n.contains("save")), "there is no save-now tool");
        let unknown = handle(dir, &json!({"jsonrpc": "2.0", "id": 3, "method": "nope"})).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn closing_the_server_stops_the_windows_it_opened() {
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let proc = format!("/proc/{}", child.id());
        track(child);
        assert!(std::path::Path::new(&proc).exists());
        close_opened();
        assert!(!std::path::Path::new(&proc).exists(), "the opened window was left running");
    }

    #[test]
    fn with_no_control_folder_there_are_no_windows() {
        let dir = civil_engine::test_support::TempDir::new("mcp-none");
        let result = call_tool(&dir.join("absent"), "controls", &json!({}));
        assert_eq!(result["isError"], true);
        let listed = call_tool(&dir.join("absent"), "windows", &json!({}));
        assert!(listed["content"][0]["text"].as_str().unwrap().contains("\"windows\": []"));
    }

    #[test]
    fn dead_windows_are_dropped_with_their_files() {
        let dir = civil_engine::test_support::TempDir::new("mcp-dead");
        let json_path = dir.join("4194300.json");
        std::fs::write(&json_path, json!({"pid": 4194300, "title": "x", "kind": "profile", "project": "p", "token": "t"}).to_string())
            .unwrap();
        assert!(list_windows(&dir.join("")).is_empty());
        assert!(!json_path.exists());
    }
}
