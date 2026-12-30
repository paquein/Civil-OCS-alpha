//! Reading a project file that may be damaged (Hunt 50).
//!
//! Many project files are read as "the stored value, or the default when
//! there is none". When the file exists but cannot be parsed (truncated,
//! empty, a `null` where a number goes, the wrong type), falling back to the
//! default is only safe if nothing then writes the default over the real
//! file. [`read`] keeps the damaged file: it copies it to `<file>.damaged`
//! before returning `None`, and queues a message naming the file, which the
//! plugin shows after the command ([`take_warnings`]).
//! [`before_overwrite`] does the same before an object is saved over a
//! file that listings skipped as unreadable.

use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Messages from the panels worker thread: no command is running there, so
/// the next command shows them.
static WORKER_WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    /// Messages from this thread. A command runs on one thread, so it shows
    /// exactly its own (and tests running in parallel do not take each
    /// other's).
    static WARNINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where a damaged `path` is kept.
pub fn damaged_copy(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".damaged");
    PathBuf::from(s)
}

/// Messages queued on this thread (and by the panels worker) since the last
/// call, without repeats.
pub fn take_warnings() -> Vec<String> {
    let mut out = WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()));
    {
        let mut w = WORKER_WARNINGS.lock().unwrap_or_else(|e| e.into_inner());
        out.append(&mut w);
    }
    let mut seen = Vec::new();
    out.retain(|m| {
        let new = !seen.contains(m);
        if new {
            seen.push(m.clone());
        }
        new
    });
    out
}

/// The panels worker runs no command, so its messages are not this
/// thread's: they wait for the next command on any thread.
fn is_worker(thread_name: Option<&str>) -> bool {
    thread_name == Some("civil-panels")
}

fn warn(msg: String) {
    let push = |w: &mut Vec<String>| {
        if w.len() < 20 && !w.contains(&msg) {
            w.push(msg.clone());
        }
    };
    if is_worker(std::thread::current().name()) {
        push(&mut WORKER_WARNINGS.lock().unwrap_or_else(|e| e.into_inner()));
    } else {
        WARNINGS.with(|w| push(&mut w.borrow_mut()));
    }
}

/// Keep `text` (the damaged content of `path`) beside it: `<file>.damaged`,
/// or `<file>.damaged.2`, `.3`, ... when an earlier copy holds different
/// content. An earlier copy is never overwritten (it may be the real data,
/// where a later one is already a default). `None` when nothing could be kept.
fn keep_copy(path: &Path, text: &[u8]) -> Option<PathBuf> {
    let first = damaged_copy(path);
    for n in 1..=20 {
        let copy = if n == 1 {
            first.clone()
        } else {
            let mut s = first.as_os_str().to_owned();
            s.push(format!(".{n}"));
            PathBuf::from(s)
        };
        match std::fs::read(&copy) {
            Ok(old) if old == text => return Some(copy),
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return std::fs::write(&copy, text).ok().map(|_| copy);
            }
            Err(_) => continue,
        }
    }
    None
}

fn damaged_message(path: &Path, err: &dyn std::fmt::Display, text: &[u8], what: &str) -> String {
    let kept = match keep_copy(path, text) {
        Some(copy) => format!(", a copy is kept as {}", copy.display()),
        None => String::new(),
    };
    format!("Civil-OCS: {} is damaged ({err}); {what}{kept}.", path.display())
}

/// The value stored in `path`: `None` when there is no file, and also `None`
/// (after keeping a copy as `<file>.damaged` and queueing a message naming
/// the file) when it exists but cannot be read or parsed.
pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            warn(unreadable_message(path, &e));
            return None;
        }
    };
    match serde_json::from_slice(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            warn(damaged_message(path, &e, &text, "it is ignored"));
            None
        }
    }
}

fn unreadable_message(path: &Path, e: &std::io::Error) -> String {
    format!("Civil-OCS: cannot read {}: {e}.", path.display())
}

/// [`read`], or the default when there is no usable file.
pub fn read_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    read(path).unwrap_or_default()
}

/// Call before writing an object over `path`. A file that exists but does not
/// parse as `T` (listings skip it, so the writer would not know it is there)
/// is kept as `<file>.damaged` and named in a message; the write may then go
/// ahead. Returns the parsed old value when it is good.
pub fn before_overwrite<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            warn(unreadable_message(path, &e));
            return None;
        }
    };
    match serde_json::from_slice(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            warn(damaged_message(path, &e, &text, "it is replaced by the new save"));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn a_damaged_file_is_kept_and_named_not_replaced_by_the_default() {
        let d = TempDir::new("damaged");
        let f = d.join("criteria.json");
        for (i, bad) in ["", "{\"a\":", "[null]", "\"text\""].into_iter().enumerate() {
            std::fs::write(&f, bad).unwrap();
            let _ = std::fs::remove_file(damaged_copy(&f));
            let v: Vec<f64> = read_or_default(&f);
            assert!(v.is_empty(), "case {i}");
            assert_eq!(std::fs::read(damaged_copy(&f)).unwrap(), bad.as_bytes(), "case {i}: a copy is kept");
            assert!(take_warnings().iter().any(|w| w.contains("criteria.json") && w.contains("damaged")), "case {i}");
        }
    }

    #[test]
    fn a_missing_or_good_file_says_nothing() {
        let d = TempDir::new("damaged-ok");
        let f = d.join("a.json");
        assert!(read::<Vec<f64>>(&f).is_none());
        std::fs::write(&f, "[1.5]").unwrap();
        assert_eq!(read::<Vec<f64>>(&f), Some(vec![1.5]));
        assert!(!damaged_copy(&f).exists());
    }

    #[test]
    fn the_first_damaged_copy_is_never_overwritten() {
        let d = TempDir::new("damaged-first");
        let f = d.join("a.json");
        std::fs::write(&f, "{real").unwrap();
        assert!(read::<Vec<f64>>(&f).is_none());
        std::fs::write(&f, "{later").unwrap();
        assert!(read::<Vec<f64>>(&f).is_none());
        assert_eq!(std::fs::read_to_string(damaged_copy(&f)).unwrap(), "{real");
    }

    #[test]
    fn a_second_damaged_content_gets_its_own_copy_and_the_message_names_it() {
        let d = TempDir::new("damaged-second");
        let f = d.join("a.json");
        std::fs::write(&f, "{real").unwrap();
        assert!(read::<Vec<f64>>(&f).is_none());
        std::fs::write(&f, "{later").unwrap();
        let _ = take_warnings();
        assert!(read::<Vec<f64>>(&f).is_none());
        let w = take_warnings();
        let second = d.join("a.json.damaged.2");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "{later");
        assert_eq!(std::fs::read_to_string(damaged_copy(&f)).unwrap(), "{real");
        assert!(w.iter().any(|m| m.contains("a.json.damaged.2")), "{w:?}");
        // The same content again makes no new copy.
        assert!(read::<Vec<f64>>(&f).is_none());
        assert!(!d.join("a.json.damaged.3").exists());
    }

    #[test]
    fn before_overwrite_keeps_a_file_that_is_not_its_type() {
        let d = TempDir::new("damaged-overwrite");
        let f = d.join("A.json");
        assert!(before_overwrite::<Vec<f64>>(&f).is_none());
        assert!(take_warnings().is_empty());
        std::fs::write(&f, "[1.0]").unwrap();
        assert_eq!(before_overwrite::<Vec<f64>>(&f), Some(vec![1.0]));
        assert!(take_warnings().is_empty());
        std::fs::write(&f, "[null]").unwrap();
        assert!(before_overwrite::<Vec<f64>>(&f).is_none());
        assert_eq!(std::fs::read_to_string(damaged_copy(&f)).unwrap(), "[null]");
        assert!(take_warnings().iter().any(|m| m.contains("A.json")));
    }

    #[test]
    fn messages_are_per_thread_except_the_panels_worker() {
        let d = TempDir::new("damaged-threads");
        let f = d.join("t.json");
        std::fs::write(&f, "{").unwrap();
        let _ = take_warnings();
        assert!(read::<Vec<f64>>(&f).is_none());
        let other = std::thread::spawn(take_warnings).join().unwrap();
        assert!(other.is_empty(), "another thread must not take this one's message");
        assert_eq!(take_warnings().len(), 1);
        // (The worker's list is shared by every thread, so a parallel test
        // could drain it: the routing is checked, not the list.)
        assert!(is_worker(Some("civil-panels")) && !is_worker(Some("main")) && !is_worker(None));
    }

    #[test]
    fn invalid_utf8_is_kept_as_raw_bytes_in_both_paths() {
        let d = TempDir::new("damaged-utf8");
        let f = d.join("u.json");
        let raw: &[u8] = b"[\"caf\xe9\"]";
        std::fs::write(&f, raw).unwrap();
        let _ = take_warnings();
        assert!(read::<Vec<String>>(&f).is_none());
        assert_eq!(std::fs::read(damaged_copy(&f)).unwrap(), raw);
        assert!(take_warnings().iter().any(|m| m.contains("u.json") && m.contains("damaged")));
        let g = d.join("v.json");
        std::fs::write(&g, raw).unwrap();
        assert!(before_overwrite::<Vec<String>>(&g).is_none());
        assert_eq!(std::fs::read(damaged_copy(&g)).unwrap(), raw);
        assert!(take_warnings().iter().any(|m| m.contains("v.json")));
    }

    #[test]
    fn other_read_errors_are_named_without_a_not_changed_promise() {
        let d = TempDir::new("damaged-readerr");
        // A directory where the file should be: reading it fails, not NotFound.
        let f = d.join("dir.json");
        std::fs::create_dir(&f).unwrap();
        let _ = take_warnings();
        assert!(read::<Vec<f64>>(&f).is_none());
        let w = take_warnings();
        assert!(w.iter().any(|m| m.contains("dir.json") && !m.contains("not changed")), "{w:?}");
        assert!(before_overwrite::<Vec<f64>>(&f).is_none());
        assert!(take_warnings().iter().any(|m| m.contains("dir.json")));
    }
}
