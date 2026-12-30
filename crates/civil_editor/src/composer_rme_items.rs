// SPDX-License-Identifier: GPL-3.0-only
//! RME's own item list, for the **RME item** box (U8, the user: "i dont
//! know them by heart how do i know the code").
//!
//! The items are read from RME's pricing database, table `item_master`
//! (`item_id`, `description`, `unit`, `category`). **The database is RME's:
//! it is only ever read.** It is opened read-only and immutable
//! (`file:…?mode=ro&immutable=1`), so SQLite takes no lock on it and makes
//! no journal, WAL or shared-memory file beside it, whatever journal mode
//! RME uses; nothing here writes it, copies over it or creates it. If RME
//! is saving at that instant the read may fail: the box then falls back to
//! typing, and Refresh reads again.
//!
//! Where it is looked for, first found wins:
//! 1. the `RME_DB` environment variable;
//! 2. `rme_db` in the composer's settings, `civil-composer.json` beside
//!    the default library folder (`~/.config/OpenCADStudio/`);
//! 3. `~/Projects/RME/regina_pricing.db`.

use std::path::{Path, PathBuf};

/// One item of RME's `item_master`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::composer) struct RmeItem {
    /// `CON-19`.
    pub(in crate::composer) code: String,
    pub(in crate::composer) description: String,
    /// `Lm`, `m2`, `each`… as RME writes it.
    pub(in crate::composer) unit: String,
    /// `Concrete Work`.
    pub(in crate::composer) category: String,
}

impl RmeItem {
    /// `Install Standard Curb and Gutter · Lm · Concrete Work`: what the
    /// list shows after the code. Empty parts are left out.
    pub(in crate::composer) fn about(&self) -> String {
        [&self.description, &self.unit, &self.category].into_iter().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" \u{b7} ")
    }

    /// Whether every word of `query` is somewhere in the code, description,
    /// unit or category, ignoring case. An empty query matches.
    fn matches(&self, query: &str) -> bool {
        let hay = format!("{} {} {} {}", self.code, self.description, self.unit, self.category).to_lowercase();
        query.split_whitespace().all(|word| hay.contains(&word.to_lowercase()))
    }
}

/// RME's items as the composer has them: read, or not found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::composer) struct RmeItems {
    /// The database they were read from; `None` when none was.
    pub(in crate::composer) source: Option<PathBuf>,
    /// By category, then by code (`CON-2` before `CON-10`).
    pub(in crate::composer) items: Vec<RmeItem>,
    /// Every place looked in, in order, with why it gave nothing (`not
    /// there`, or the read's own error). Empty when nothing was looked for.
    pub(in crate::composer) looked: Vec<(PathBuf, String)>,
    /// The composer's settings file, where `rme_db` can name the database
    /// (for the fallback's line); `None` when no machine was looked on.
    pub(in crate::composer) settings: Option<PathBuf>,
}

impl RmeItems {
    /// Whether there is a list to pick from.
    pub(in crate::composer) fn found(&self) -> bool {
        self.source.is_some()
    }

    /// The item with this code, ignoring case.
    pub(in crate::composer) fn find(&self, code: &str) -> Option<&RmeItem> {
        self.items.iter().find(|item| item.code.eq_ignore_ascii_case(code.trim()))
    }

    /// The items `query` finds: every word in the code, description, unit
    /// or category. A query that is a code's start puts those codes first
    /// (`con-1` gives `CON-1`, `CON-10`… before an item that only mentions
    /// it).
    pub(in crate::composer) fn search(&self, query: &str) -> Vec<&RmeItem> {
        let q = query.trim().to_lowercase();
        let mut out: Vec<&RmeItem> = self.items.iter().filter(|item| item.matches(&q)).collect();
        if !q.is_empty() {
            // Stable: within each group the list's own order stays.
            out.sort_by_key(|item| !item.code.to_lowercase().starts_with(&q));
        }
        out
    }

    /// Where the list was looked for and why each place gave nothing, for
    /// the fallback's line: `/a/b.db (not there); /c/d.db (…)`.
    pub(in crate::composer) fn looked_text(&self) -> String {
        self.looked.iter().map(|(path, why)| format!("{} ({why})", path.display())).collect::<Vec<_>>().join("; ")
    }

    /// Read the first database of `candidates` that is there and reads.
    pub(in crate::composer) fn from_candidates(candidates: &[PathBuf]) -> Self {
        let mut looked = Vec::new();
        for path in candidates {
            if !path.is_file() {
                looked.push((path.clone(), "not there".to_owned()));
                continue;
            }
            match load(path) {
                Ok(items) => return Self { source: Some(path.clone()), items, looked, settings: None },
                Err(error) => looked.push((path.clone(), error)),
            }
        }
        Self { source: None, items: Vec::new(), looked, settings: None }
    }

    /// Look in the usual places ([`candidates`]) of this machine.
    pub(in crate::composer) fn find_on_this_machine() -> Self {
        let config = civil_engine::starter::default_library_folder().parent().map(Path::to_path_buf).unwrap_or_default();
        let settings = settings_file(&config);
        let mut found = Self::from_candidates(&candidates(std::env::var_os("RME_DB").map(PathBuf::from), &settings, &civil_engine::paths::home()));
        found.settings = Some(settings);
        found
    }
}

/// The composer's settings file in the configuration folder `config`.
pub(in crate::composer) fn settings_file(config: &Path) -> PathBuf {
    config.join("civil-composer.json")
}

/// `rme_db` of the settings file, when it names a path.
fn settings_db(settings: &Path) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(settings).ok()?).ok()?;
    let path = value.get("rme_db")?.as_str()?.trim();
    (!path.is_empty()).then(|| expand_home(path))
}

/// `~/x` as the user's home's `x`; anything else as written.
fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => civil_engine::paths::home().join(rest),
        None => PathBuf::from(path),
    }
}

/// Where RME's database is looked for, in order: `RME_DB`, the settings
/// file's `rme_db`, then RME's own place under `home`. Each place once.
pub(in crate::composer) fn candidates(env: Option<PathBuf>, settings: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let usual = (!home.as_os_str().is_empty()).then(|| home.join("Projects").join("RME").join("regina_pricing.db"));
    for path in [env.filter(|p| !p.as_os_str().is_empty()), settings_db(settings), usual].into_iter().flatten() {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// `path` as a SQLite URI that can only read: `mode=ro` refuses writes and
/// never creates the file, `immutable=1` takes no lock and makes no side
/// file. The path's own `%`, `?` and `#` are escaped.
fn read_only_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for c in path.to_string_lossy().chars() {
        match c {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            c => uri.push(c),
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    uri
}

/// A code's sort key: its letters, then its number (`CON-2` before
/// `CON-10`), then the code itself.
fn code_key(code: &str) -> (String, u64, String) {
    let upper = code.to_uppercase();
    let digits_at = upper.find(|c: char| c.is_ascii_digit()).unwrap_or(upper.len());
    let number: String = upper[digits_at..].chars().take_while(char::is_ascii_digit).collect();
    (upper[..digits_at].to_owned(), number.parse().unwrap_or(0), upper)
}

/// RME's items from the database at `path`, read-only. An error is the
/// sentence the fallback shows.
pub(in crate::composer) fn load(path: &Path) -> Result<Vec<RmeItem>, String> {
    use rusqlite::{Connection, OpenFlags};
    // READ_ONLY in the flags as well as in the URI: neither alone is left
    // to be the only thing between this window and RME's prices.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let read = || -> rusqlite::Result<Vec<RmeItem>> {
        let db = Connection::open_with_flags(read_only_uri(path), flags)?;
        let mut statement = db.prepare("SELECT item_id, description, unit, category FROM item_master WHERE item_id IS NOT NULL")?;
        let text = |row: &rusqlite::Row<'_>, i: usize| -> rusqlite::Result<String> { Ok(row.get::<_, Option<String>>(i)?.unwrap_or_default().trim().to_owned()) };
        let rows = statement.query_map([], |row| Ok(RmeItem { code: text(row, 0)?, description: text(row, 1)?, unit: text(row, 2)?, category: text(row, 3)? }))?;
        rows.collect()
    };
    let mut items = read().map_err(|e| format!("could not be read: {e}"))?;
    items.retain(|item| !item.code.is_empty());
    items.sort_by(|a, b| (a.category.to_lowercase(), code_key(&a.code)).cmp(&(b.category.to_lowercase(), code_key(&b.code))));
    Ok(items)
}

#[cfg(test)]
pub(in crate::composer) mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;

    /// A database shaped like RME's, written by the test (never RME's own).
    pub(in crate::composer) fn sample_db(path: &Path) {
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE item_master (item_id TEXT PRIMARY KEY, description TEXT, unit TEXT, master_price REAL, category TEXT);
             INSERT INTO item_master VALUES ('CON-10', 'Install Standard Curb and Gutter', 'Lm', 204.12, 'Concrete Work');
             INSERT INTO item_master VALUES ('CON-2', 'Concrete Sidewalk', 'm2', 90.0, 'Concrete Work');
             INSERT INTO item_master VALUES ('PAV-9', 'Asphalt Surface Course', 'tonne', NULL, 'Road Work');
             INSERT INTO item_master VALUES ('LAN-3', 'Sod on 100 mm topsoil (see CON-2 for walks)', 'm2', 9.5, 'Landscape Work');
             INSERT INTO item_master VALUES ('MIS-1', NULL, NULL, NULL, NULL);",
        )
        .unwrap();
    }

    /// The folder's files with their bytes and modified times.
    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
        let mut out: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| (p.clone(), std::fs::read(&p).unwrap(), std::fs::metadata(&p).unwrap().modified().unwrap()))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn the_items_are_read_by_category_then_code_and_the_database_is_not_touched() {
        let dir = TempDir::new("rme-items");
        let db = dir.join("regina pricing #1.db");
        sample_db(&db);
        let before = snapshot(dir.path());
        let items = load(&db).unwrap();
        assert_eq!(items.iter().map(|i| i.code.as_str()).collect::<Vec<_>>(), ["MIS-1", "CON-2", "CON-10", "LAN-3", "PAV-9"], "no category first, then by category; CON-2 before CON-10");
        assert_eq!(items[2].about(), "Install Standard Curb and Gutter \u{b7} Lm \u{b7} Concrete Work");
        assert_eq!(items[0].about(), "", "an item with nothing but its code");
        // Strictly read-only: the same file, the same bytes, the same
        // time, and no journal, WAL or lock file beside it.
        assert_eq!(snapshot(dir.path()), before);
        // And it cannot be written through the way it is opened.
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI;
        let ro = rusqlite::Connection::open_with_flags(read_only_uri(&db), flags).unwrap();
        assert!(ro.execute("DELETE FROM item_master", []).is_err(), "a write is refused");
        assert_eq!(snapshot(dir.path()), before);
    }

    #[test]
    fn a_missing_database_is_never_created_and_a_wrong_file_says_why() {
        let dir = TempDir::new("rme-items-missing");
        let missing = dir.join("none.db");
        assert!(load(&missing).is_err());
        assert!(!missing.exists(), "looking for it does not make it");
        let not_a_db = dir.join("notes.db");
        std::fs::write(&not_a_db, "these are not prices").unwrap();
        let empty = dir.join("empty.db");
        rusqlite::Connection::open(&empty).unwrap().execute_batch("CREATE TABLE other (x)").unwrap();
        let good = dir.join("good.db");
        sample_db(&good);

        let found = RmeItems::from_candidates(&[missing.clone(), not_a_db.clone(), empty.clone(), good.clone(), dir.join("never looked at.db")]);
        assert_eq!(found.source.as_deref(), Some(good.as_path()), "the first that reads");
        assert_eq!(found.looked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), [missing.clone(), not_a_db.clone(), empty.clone()]);
        assert_eq!(found.looked[0].1, "not there");
        assert!(found.looked[1].1.starts_with("could not be read:") && found.looked[2].1.contains("item_master"), "{:?}", found.looked);
        assert_eq!(std::fs::read_to_string(&not_a_db).unwrap(), "these are not prices");

        let none = RmeItems::from_candidates(&[missing.clone(), not_a_db.clone()]);
        assert!(!none.found() && none.items.is_empty());
        assert_eq!(none.looked_text(), format!("{} (not there); {} ({})", missing.display(), not_a_db.display(), none.looked[1].1));
        assert!(!missing.exists());
    }

    #[test]
    fn the_search_reads_every_column_and_puts_a_matching_code_first() {
        let dir = TempDir::new("rme-items-search");
        let db = dir.join("rme.db");
        sample_db(&db);
        let items = RmeItems::from_candidates(&[db]);
        let codes = |q: &str| items.search(q).into_iter().map(|i| i.code.clone()).collect::<Vec<_>>();
        assert_eq!(codes("").len(), 5, "nothing typed: the whole list");
        assert_eq!(codes("curb"), ["CON-10"], "by description");
        assert_eq!(codes("TONNE"), ["PAV-9"], "by unit, any case");
        assert_eq!(codes("landscape"), ["LAN-3"], "by category");
        assert_eq!(codes("concrete m2"), ["CON-2"], "every word, in any column");
        assert_eq!(codes("con-2"), ["CON-2", "LAN-3"], "the code itself before an item that mentions it");
        assert_eq!(codes("zzz"), Vec::<String>::new());
        assert_eq!(items.find(" con-10 ").map(|i| i.unit.as_str()), Some("Lm"));
        assert_eq!(items.find("CON-99"), None);
    }

    #[test]
    fn the_database_is_looked_for_in_the_variable_the_settings_then_rmes_own_place() {
        let dir = TempDir::new("rme-items-places");
        let home = dir.join("home");
        let settings = settings_file(&dir.join("config"));
        let usual = home.join("Projects").join("RME").join("regina_pricing.db");
        assert_eq!(candidates(None, &settings, &home), [usual.clone()], "no settings file: RME's own place");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, r#"{"rme_db": "/data/rme/prices.db"}"#).unwrap();
        assert_eq!(candidates(Some(PathBuf::from("/env/rme.db")), &settings, &home), [PathBuf::from("/env/rme.db"), PathBuf::from("/data/rme/prices.db"), usual.clone()]);
        // An empty variable is no variable; a place named twice is one place.
        std::fs::write(&settings, format!(r#"{{"rme_db": {}}}"#, serde_json::to_string(&usual.to_string_lossy()).unwrap())).unwrap();
        assert_eq!(candidates(Some(PathBuf::new()), &settings, &home), [usual.clone()]);
        // A settings file that does not read is no setting.
        std::fs::write(&settings, "{not json").unwrap();
        assert_eq!(candidates(None, &settings, &home), [usual]);
        assert_eq!(read_only_uri(Path::new("/a b/50%?#.db")), "file:/a b/50%25%3f%23.db?mode=ro&immutable=1");
    }

    /// RME's real database on this machine, read as the composer reads it
    /// and left exactly as it was: `cargo test -p civil_editor
    /// rmes_own_database -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the machine's own RME database"]
    fn rmes_own_database_reads_and_is_left_as_it_was() {
        let found = RmeItems::find_on_this_machine();
        let Some(db) = found.source.clone() else { panic!("no database: {}", found.looked_text()) };
        let names = |dir: &Path| { let mut n: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect(); n.sort(); n };
        let state = || (names(db.parent().unwrap()), std::fs::read(&db).unwrap(), std::fs::metadata(&db).unwrap().modified().unwrap());
        let before = state();
        let items = load(&db).unwrap();
        println!("{}: {} items, first {:?}", db.display(), items.len(), items.first());
        assert!(!items.is_empty());
        assert!(state() == before, "the same files beside it, the same bytes, the same time");
    }
}
