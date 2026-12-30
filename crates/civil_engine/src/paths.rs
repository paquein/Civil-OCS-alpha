// SPDX-License-Identifier: GPL-3.0-only
//! Per-user folders on Linux and Windows. `$XDG_CONFIG_HOME` /
//! `$XDG_CACHE_HOME` win when set (as Open CAD Studio does); otherwise
//! Linux uses `~/.config` / `~/.cache` and Windows `%APPDATA%` /
//! `%LOCALAPPDATA%`, where Open CAD Studio keeps its own plugins.

use std::ffi::OsStr;
use std::path::PathBuf;

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The user's home: `$HOME`, else `%USERPROFILE%` (Windows), else empty.
pub fn home() -> PathBuf {
    var("HOME").or_else(|| var("USERPROFILE")).unwrap_or_default()
}

/// Where settings go when `$XDG_CONFIG_HOME` is not set, given `$HOME`.
pub fn config_fallback(home: Option<&OsStr>) -> PathBuf {
    if cfg!(windows) {
        if let Some(appdata) = var("APPDATA") {
            return appdata;
        }
    }
    match home.filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h).join(".config"),
        None => self::home().join(".config"),
    }
}

/// The settings base: `$XDG_CONFIG_HOME`, else [`config_fallback`].
pub fn config_base() -> PathBuf {
    var("XDG_CONFIG_HOME").unwrap_or_else(|| config_fallback(std::env::var_os("HOME").as_deref()))
}

/// The cache base: `$XDG_CACHE_HOME`, else `%LOCALAPPDATA%` on Windows,
/// else `~/.cache`.
pub fn cache_base() -> PathBuf {
    if let Some(c) = var("XDG_CACHE_HOME") {
        return c;
    }
    if cfg!(windows) {
        if let Some(local) = var("LOCALAPPDATA") {
            return local;
        }
    }
    home().join(".cache")
}

/// `path` without the `\\?\` prefix Windows' `canonicalize` puts on a
/// drive path (`\\?\C:\Jobs\A` -> `C:\Jobs\A`), so a path shown to the
/// user or stored in a project file reads as typed. Other paths (a UNC
/// `\\?\UNC\...` share, any Linux path) are left alone.
pub fn plain(path: &std::path::Path) -> PathBuf {
    match path.to_str().and_then(strip_verbatim) {
        Some(s) => PathBuf::from(s),
        None => path.to_path_buf(),
    }
}

fn strip_verbatim(s: &str) -> Option<&str> {
    let rest = s.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then_some(rest)
}

/// A relative path written with `/` between its parts, so a project file
/// that stores it reads the same on Linux and Windows (Windows takes `/`).
pub fn portable_relative(path: &std::path::Path) -> String {
    path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::{portable_relative, strip_verbatim};
    use std::path::Path;

    #[test]
    fn verbatim_drive_paths_lose_their_prefix() {
        assert_eq!(strip_verbatim(r"\\?\C:\Jobs\A"), Some(r"C:\Jobs\A"));
        assert_eq!(strip_verbatim(r"\\?\UNC\server\share"), None);
        assert_eq!(strip_verbatim(r"C:\Jobs"), None);
        assert_eq!(strip_verbatim("/home/u/Jobs"), None);
    }

    #[test]
    fn relative_paths_are_stored_with_slashes() {
        assert_eq!(portable_relative(Path::new("Sub").join("Job A").as_path()), "Sub/Job A");
        assert_eq!(portable_relative(Path::new("Job")), "Job");
    }
}
