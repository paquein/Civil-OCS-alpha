// SPDX-License-Identifier: GPL-3.0-or-later
//! What `RD_COORDSYS` offers to choose from, and the "is the data inside
//! this system's area" warning it shares with `RD_IMAGERY`.
//!
//! The lists are made once, when the command starts: systems the
//! project's imported files named, systems the project's coordinates fit
//! ([`civil_geo::catalog::suggest_best`]), and the matches of a search,
//! a page at a time.

use super::*;
use civil_geo::catalog::{self, CrsInfo, CrsKind};

/// Search matches listed at once; the others are a choice away.
/// Every name is listed at once (user, 2026-11-25: one name per line,
/// no pages; OCS v2026.47 scrolls a tall dialog). The paging code below
/// is inert with a page this long.
pub(super) const PAGE: usize = usize::MAX;
/// Fits offered near the computer's place, and again for anywhere.
const EACH: usize = 4;

/// Area text short enough for one line of a list.
fn short(area: &str) -> String {
    const MAX: usize = 70;
    let a = area.trim().trim_end_matches('.');
    if a.chars().count() <= MAX {
        a.to_owned()
    } else {
        format!("{}…", a.chars().take(MAX).collect::<String>().trim_end())
    }
}

/// `E 525000, N 5589000`.
fn en_text(x: f64, y: f64) -> String {
    format!("E {x:.0}, N {y:.0}")
}

/// The longitude and latitude of an ISO 6709 pair as time zone tables
/// write it: `+5024-10439` or `+404251-0740023`.
fn iso6709(s: &str) -> Option<(f64, f64)> {
    let split = s.char_indices().skip(1).find(|(_, c)| *c == '+' || *c == '-')?.0;
    let part = |t: &str, deg: usize| -> Option<f64> {
        let (sign, digits) = (if t.starts_with('-') { -1.0 } else { 1.0 }, t.get(1..)?);
        if !(digits.len() == deg + 2 || digits.len() == deg + 4) || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let d: f64 = digits[..deg].parse().ok()?;
        let m: f64 = digits[deg..deg + 2].parse().ok()?;
        let sec: f64 = if digits.len() == deg + 4 { digits[deg + 2..].parse().ok()? } else { 0.0 };
        Some(sign * (d + m / 60.0 + sec / 3600.0))
    };
    Some((part(&s[split..], 3)?, part(&s[..split], 2)?))
}

/// `(lon, lat)` of the zone `tz` in the text of a `zone1970.tab` or
/// `zone.tab` (tab-separated: countries, coordinates, zone, comment).
fn tz_coords(tab: &str, tz: &str) -> Option<(f64, f64)> {
    tab.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        let mut f = l.split('\t');
        let (_, coords, zone) = (f.next()?, f.next()?, f.next()?);
        (zone == tz).then(|| iso6709(coords)).flatten()
    })
}

/// The zone name in a `TZ` value or an `/etc/localtime` link target.
fn tz_name(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches(':');
    let name = s.rsplit_once("zoneinfo/").map_or(s, |(_, n)| n);
    (name.contains('/') && !name.starts_with('/')).then(|| name.to_owned())
}

/// Roughly where this computer is, `(lon, lat)`: its time zone's city.
/// Only a hint for ordering the suggestions; `None` when the system
/// does not say. Tests get none, so they do not depend on the machine.
pub(super) fn near_hint() -> Option<(f64, f64)> {
    if cfg!(test) {
        return None;
    }
    let tz = std::env::var("TZ").ok().and_then(|v| tz_name(&v)).or_else(|| std::fs::read_link("/etc/localtime").ok().and_then(|l| tz_name(&l.to_string_lossy())))?;
    ["/usr/share/zoneinfo/zone1970.tab", "/usr/share/zoneinfo/zone.tab"].iter().find_map(|f| tz_coords(&std::fs::read_to_string(f).ok()?, &tz))
}

/// The middle of everything in the project (east, north), if it has
/// anything with coordinates.
pub(super) fn data_centre(p: &Project) -> Option<(f64, f64)> {
    super::imagery::project_extent(p).ok().map(|b| b.center())
}

/// Why `(x, y)` (east, north) looks wrong for the system `code`, or
/// `None` when it lands inside the system's area of use (or the code is
/// not in the list). `what` names the coordinate: "Your data", "The
/// area's centre". The text ends with the systems the numbers do fit.
pub(super) fn area_warning(code: u32, x: f64, y: f64, what: &str, near: Option<(f64, f64)>) -> Option<String> {
    let c = catalog::check(code, x, y)?;
    if c.inside {
        return None;
    }
    let lands = match c.lonlat {
        Some((lon, lat)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => format!("lands at {}", catalog::lat_lon_text(lon, lat)),
        _ => "lands nowhere on the globe".into(),
    };
    let mut best: Vec<String> = Vec::new();
    for s in catalog::suggest_best(x, y, near, 1) {
        if s.info.code != code {
            best.push(s.info.label());
        }
    }
    let meant = match best.len() {
        0 => " No built-in metric system fits these numbers; check the coordinates.".to_string(),
        _ => format!(" Did you mean {}? RD_COORDSYS lists the systems that fit.", best.join(" or ")),
    };
    Some(format!("{what} at {} {lands} — outside {}'s area ({}).{meant}", en_text(x, y), c.info.label(), c.info.area.trim_end_matches('.')))
}

/// One system offered in the list.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Offer {
    pub code: u32,
    /// The row's words, after its heading.
    pub text: String,
}

/// What a row of the list does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Pick {
    /// The first row: nothing chosen, the typed fields count.
    Typed,
    System(u32),
    /// Show the matches from this one on.
    Page(usize),
}

/// The systems `RD_COORDSYS` offers.
#[derive(Debug, Default)]
pub(super) struct Picker {
    files: Vec<Offer>,
    fits: Vec<Offer>,
    /// The data's middle the fits were made for.
    centre: Option<(f64, f64)>,
    /// The search these matches answer; empty before any search.
    pub query: String,
    found: Vec<&'static CrsInfo>,
    page: usize,
}

impl Picker {
    /// The offers for a project: its files' systems and the fits of its
    /// data, ordered with `near`.
    pub fn of(p: &Project, near: Option<(f64, f64)>) -> Self {
        let centre = data_centre(p);
        Self { files: from_files(p), fits: centre.map(|(x, y)| fits(x, y, near)).unwrap_or_default(), centre, ..Self::default() }
    }

    /// Run a search; the first page of its matches is listed next.
    pub fn search(&mut self, query: &str) {
        self.query = query.trim().to_owned();
        self.found = catalog::search(&self.query);
        self.page = 0;
    }

    pub fn show_page(&mut self, start: usize) {
        self.page = start.min(self.found.len().saturating_sub(1)) / PAGE * PAGE;
    }

    fn listed(&self) -> std::ops::Range<usize> {
        self.page..self.page.saturating_add(PAGE).min(self.found.len())
    }

    /// Every row of the list, with what choosing it does.
    pub fn rows(&self) -> Vec<(String, Pick)> {
        let mut out = vec![("Nothing chosen here: use the EPSG code typed below".to_string(), Pick::Typed)];
        // A system is listed once, under its first heading.
        let mut seen: Vec<u32> = Vec::new();
        for i in self.listed() {
            let f = self.found[i];
            let kind = if f.kind == CrsKind::Geographic { " [degrees]" } else { "" };
            out.push((format!("Found: {}{kind} — {}", f.label(), short(f.area)), Pick::System(f.code)));
            seen.push(f.code);
        }
        let n = self.found.len();
        for start in (0..n).step_by(PAGE).filter(|s| *s != self.page) {
            out.push((format!("Show matches {} to {} of {n}", start + 1, start.saturating_add(PAGE).min(n)), Pick::Page(start)));
        }
        for (head, offers) in [("From your files", &self.files), ("Fits your data", &self.fits)] {
            for o in offers.iter() {
                if !seen.contains(&o.code) {
                    seen.push(o.code);
                    out.push((format!("{head}: {}", o.text), Pick::System(o.code)));
                }
            }
        }
        out
    }

    /// What the list holds, in words for the dialog.
    pub fn summary(&self) -> String {
        let mut s = Vec::new();
        if !self.query.is_empty() {
            s.push(match self.found.len() {
                0 => format!("No system matches '{}': try fewer words, a place, or a code.", self.query),
                n if n > PAGE => format!("{n} systems match '{}'; matches {} to {} are in the list, and its 'Show matches' rows give the others.", self.query, self.listed().start + 1, self.listed().end),
                n => format!("{} {} '{}': {} in the list.", plural(n, "system"), one_or(n, "matches", "match"), self.query, one_or(n, "it is", "they are")),
            });
        }
        if !self.files.is_empty() {
            s.push("'From your files' are systems this project's imported files and fetched pictures name.".into());
        }
        match (self.centre, self.fits.is_empty()) {
            (Some((x, y)), false) => s.push(format!(
                "'Fits your data' are systems in which the project's middle ({}) lands inside the system's own area. Numbers alone cannot tell one zone from the next: check the place each row names.",
                en_text(x, y)
            )),
            (Some((x, y)), true) => s.push(format!("No built-in metric system fits the project's middle ({}).", en_text(x, y))),
            (None, _) => s.push("The project has no points, alignments or surfaces yet, so no system can be suggested from its data.".into()),
        }
        s.join(" ")
    }
}

/// The systems the project's files name: LandXML and LAS imports
/// (`crs_seen.json`), fetched terrain and imagery (their records).
fn from_files(p: &Project) -> Vec<Offer> {
    let mut seen: Vec<(u32, String)> = p.crs_seen().into_iter().rev().map(|s| (s.epsg, s.from)).collect();
    seen.extend(crate::terrain::Sidecar::list(&p.dir).into_iter().map(|s| (s.epsg, format!("terrain '{}'", s.name))));
    seen.extend(crate::imagery::Sidecar::list(&p.dir).into_iter().map(|s| (s.epsg, format!("imagery '{}'", s.name))));
    let mut out: Vec<Offer> = Vec::new();
    for (code, from) in seen {
        if out.iter().any(|o| o.code == code) {
            continue;
        }
        let label = catalog::info(code).map_or_else(|| format!("EPSG:{code}"), CrsInfo::label);
        out.push(Offer { code, text: format!("{label} — from {from}") });
    }
    out
}

/// The systems `(x, y)` fits, each with where it lands.
fn fits(x: f64, y: f64, near: Option<(f64, f64)>) -> Vec<Offer> {
    catalog::suggest_best(x, y, near, EACH)
        .into_iter()
        .map(|s| Offer { code: s.info.code, text: format!("{} — lands at {}: {}", s.info.label(), catalog::lat_lon_text(s.lon, s.lat), short(s.info.area)) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::profiles_hunt::{with_config, TestHost};
    use civil_engine::points::{CogoPoint, PointStore};
    use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
    use std::collections::HashMap;

    /// A project with three points around `(e, n)`.
    pub(in crate::commands) fn project_at(tag: &str, e: f64, n: f64) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let mut store = PointStore::default();
        for (i, (de, dn)) in [(-200.0, -150.0), (200.0, 150.0), (0.0, 0.0)].iter().enumerate() {
            store.points.push(CogoPoint { number: i as u32 + 1, name: None, northing: n + dn, easting: e + de, elevation: None, desc: String::new(), layer: None });
        }
        p.save_points(&store).unwrap();
        p
    }

    fn systems(rows: &[(String, Pick)], head: &str) -> Vec<u32> {
        rows.iter().filter(|(t, _)| t.starts_with(head)).filter_map(|(_, p)| if let Pick::System(c) = p { Some(*c) } else { None }).collect()
    }

    #[test]
    fn time_zone_tables_give_a_place() {
        let tab = "# comment\nCA\t+5024-10439\tAmerica/Regina\tCST - SK (most areas)\nSV\t+1342-08912\tAmerica/El_Salvador\nUS\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n";
        let (lon, lat) = tz_coords(tab, "America/Regina").unwrap();
        assert!((lon + 104.65).abs() < 1e-9 && (lat - 50.4).abs() < 1e-9, "{lon} {lat}");
        let (lon, lat) = tz_coords(tab, "America/New_York").unwrap();
        assert!((lon + 74.0064).abs() < 1e-3 && (lat - 40.7142).abs() < 1e-3, "{lon} {lat}");
        assert_eq!(tz_coords(tab, "Europe/Paris"), None);
        assert_eq!(iso6709("5024-10439"), None);
        assert_eq!(iso6709("+50-104"), None);
        assert_eq!(tz_name("/usr/share/zoneinfo/America/Regina").as_deref(), Some("America/Regina"));
        assert_eq!(tz_name(":America/El_Salvador").as_deref(), Some("America/El_Salvador"));
        assert_eq!(tz_name("UTC"), None);
        assert_eq!(tz_name("/etc/somewhere/else"), None);
        assert_eq!(near_hint(), None, "tests never ask the machine");
    }

    /// The real case: Regina coordinates in a project set to El Salvador
    /// Lambert are warned about, with UTM 13N as the suggestion.
    #[test]
    fn data_outside_the_system_area_is_warned_about() {
        let w = area_warning(5460, 525_000.0, 5_589_000.0, "Your data", Some((-104.65, 50.4))).unwrap();
        assert!(w.starts_with("Your data at E 525000, N 5589000 lands at lat "), "{w}");
        assert!(w.contains("— outside Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)'s area (El Salvador - onshore)."), "{w}");
        assert!(w.contains("Did you mean NAD83(CSRS) / UTM zone 13N (EPSG:2957)"), "{w}");
        // The other way round: El Salvador numbers in UTM 13N.
        let w = area_warning(2957, 410_034.0, 273_896.0, "Your data", None).unwrap();
        assert!(w.contains("Did you mean Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)?"), "{w}");
        // Inside, or a code the list does not have: nothing to say.
        assert_eq!(area_warning(2957, 525_000.0, 5_589_000.0, "Your data", None), None);
        assert_eq!(area_warning(5460, 410_034.0, 273_896.0, "Your data", None), None);
        assert_eq!(area_warning(999_999, 0.0, 0.0, "Your data", None), None);
    }

    #[test]
    fn the_list_offers_files_fits_and_pages_of_matches() {
        let p = project_at("coordpick-list", 525_000.0, 5_589_000.0);
        p.note_crs_seen(26913, "survey.las");
        p.note_crs_seen(26913, "survey.las");
        p.note_crs_seen(2957, "road.xml");
        assert_eq!(p.crs_seen().len(), 2, "the same note is kept once");
        let mut k = Picker::of(&p, Some((-104.65, 50.4)));
        let rows = k.rows();
        assert_eq!(rows[0].1, Pick::Typed);
        assert_eq!(systems(&rows, "From your files"), [2957, 26913], "newest first");
        assert!(rows.iter().any(|(t, _)| t == "From your files: NAD83 / UTM zone 13N (EPSG:26913) — from survey.las"), "{rows:?}");
        // 2957 and 26913 are listed under the files; the fits add the rest.
        let fit = systems(&rows, "Fits your data");
        assert!(fit.contains(&32613) && !fit.contains(&2957) && !fit.contains(&5460), "{fit:?}");
        assert!(rows.iter().any(|(t, _)| t.starts_with("Fits your data: WGS 84 / UTM zone 13N (EPSG:32613) — lands at lat 50.45°N, lon 104.65°W: ")), "{rows:?}");
        assert!(k.summary().contains("E 525000, N 5589000"));

        // A search lists every match at once: no pages, no "Show matches"
        // rows (user, 2026-11-25).
        k.search(" utm 16 ");
        let rows = k.rows();
        let found = systems(&rows, "Found");
        assert!(found.len() > 12, "every match is listed, not a first dozen: {}", found.len());
        assert_eq!(found[..3], [3160, 26916, 32616]);
        assert!(!rows.iter().any(|(text, p)| matches!(p, Pick::Page(_)) || text.starts_with("Show matches")), "no page rows");
        let mut unique = found.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), found.len(), "no system twice");

        k.search("Salvador");
        assert_eq!(systems(&k.rows(), "Found")[0], 5460);
        k.search("zzzz");
        assert!(systems(&k.rows(), "Found").is_empty() && k.summary().starts_with("No system matches 'zzzz'"));
    }

    #[test]
    fn el_salvador_data_is_offered_its_lambert_and_an_empty_project_nothing() {
        let p = project_at("coordpick-es", 410_034.0, 273_896.0);
        let k = Picker::of(&p, Some((-104.65, 50.4)));
        let fit = systems(&k.rows(), "Fits your data");
        assert!(fit.contains(&5460) && !fit.contains(&32616), "{fit:?}");
        let empty = crate::project::tests::temp_project("coordpick-empty");
        let k = Picker::of(&empty, None);
        assert_eq!(k.rows().len(), 1);
        assert!(k.summary().contains("no points, alignments or surfaces yet"));
    }

    fn warnings(host: &TestHost) -> Vec<&String> {
        host.infos.iter().filter(|m| m.contains("WARNING")).collect()
    }

    /// The guard warns and still saves; a system the data fits says nothing.
    #[test]
    fn the_command_warns_about_a_system_the_data_is_outside_of() {
        let p = project_at("coordpick-warn", 525_000.0, 5_589_000.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            coord_sys(&mut host, "EPSG=5460");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(p.coord_system().unwrap().label(), "Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)", "saved, with the system's name");
            let w = warnings(&host);
            assert_eq!(w.len(), 1, "{:?}", host.infos);
            assert!(w[0].contains("Your data at E 525000, N 5589000 lands at lat ") && w[0].contains("outside Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)'s area (El Salvador - onshore)"), "{}", w[0]);
            assert!(w[0].contains("Did you mean "), "{}", w[0]);
            // SHOW says it again; the right system says nothing.
            coord_sys(&mut host, "SHOW");
            assert_eq!(warnings(&host).len(), 2);
            host.infos.clear();
            coord_sys(&mut host, "EPSG=2957");
            assert!(warnings(&host).is_empty(), "{:?}", host.infos);
            assert_eq!(p.coord_system().unwrap().label(), "NAD83(CSRS) / UTM zone 13N (EPSG:2957)");
            // A typed name is kept until the code changes without one.
            coord_sys(&mut host, "EPSG=2957 NAME=Site_grid");
            assert_eq!(p.coord_system().unwrap().label(), "Site grid (EPSG:2957)");
            coord_sys(&mut host, "NAME=Site_grid_2");
            assert_eq!(p.coord_system().unwrap().label(), "Site grid 2 (EPSG:2957)");
            coord_sys(&mut host, "EPSG=26913");
            assert_eq!(p.coord_system().unwrap().label(), "NAD83 / UTM zone 13N (EPSG:26913)");
            // A code the built-in list lacks is kept, with a warning.
            host.infos.clear();
            coord_sys(&mut host, "EPSG=999999");
            assert!(host.errors.is_empty() && warnings(&host).len() == 1 && warnings(&host)[0].contains("not in the built-in list"), "{:?}", host.infos);
            coord_sys(&mut host, "CLEAR");
            assert!(p.coord_system().is_none());
        });
    }

    fn options(def: &DialogDef) -> Vec<String> {
        match def.rows.iter().flat_map(|r| &r.controls).find(|c| c.id() == Some("pick")) {
            Some(DialogControl::Choice { options, default_index: 0, .. }) => options.clone(),
            other => panic!("no System list: {other:?}"),
        }
    }

    fn submit(d: &mut Box<dyn InteractiveCommand>, pick: usize, search: &str, epsg: &str) -> CommandStep {
        let values = HashMap::from([
            ("pick".to_string(), DialogValue::Choice { index: pick, text: String::new() }),
            ("search".to_string(), DialogValue::Text(search.to_string())),
            ("epsg".to_string(), DialogValue::Text(epsg.to_string())),
            ("name".to_string(), DialogValue::Text(String::new())),
            ("clear".to_string(), DialogValue::Bool(false)),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    /// The bare command's dialog: choose a fit, or search, page and choose.
    /// Only OK on a system dispatches, and it dispatches the typed form.
    #[test]
    fn the_dialog_lists_searches_pages_and_dispatches_the_typed_form() {
        let p = project_at("coordpick-dialog", 410_034.0, 273_896.0);
        p.note_crs_seen(32616, "old.xml");
        let mut host = TestHost::new();
        with_config(&p, || coord_sys(&mut host, ""));
        assert_eq!(host.started.len(), 1);
        let mut d = host.started.pop().unwrap();
        let rows = options(&d.modal_dialog().unwrap());
        assert_eq!(rows[1], "From your files: WGS 84 / UTM zone 16N (EPSG:32616) — from old.xml");
        let fit = rows.iter().position(|r| r.starts_with("Fits your data: Ocotepeque 1935 / El Salvador Lambert (EPSG:5460) — lands at lat 13.58°N, lon 89.83°W: El Salvador - onshore")).expect("5460 is offered");
        // Choosing a row sets it, whatever the search box holds.
        assert!(matches!(submit(&mut d, fit, "", ""), CommandStep::Dispatch(l) if l == "RD_COORDSYS EPSG=5460"));
        assert!(d.modal_dialog().is_none(), "answered");

        // Search, then the second page, then a system on it.
        with_config(&p, || coord_sys(&mut host, ""));
        let mut d = host.started.pop().unwrap();
        assert!(matches!(submit(&mut d, 0, "UTM 16", ""), CommandStep::NeedPoint));
        let rows = options(&d.modal_dialog().expect("shown again with the matches"));
        assert!(rows[1].starts_with("Found: NAD83(CSRS) / UTM zone 16N (EPSG:3160) — Canada between 90°W and 84°W") && rows[1].ends_with('…'), "{}", rows[1]);
        // Every match is in the list at once; a late one is chosen straight
        // from it, with no page to turn first.
        let found = rows.iter().filter(|r| r.starts_with("Found: ")).count();
        assert!(found > 12 && !rows.iter().any(|r| r.starts_with("Show matches")), "{found} matches, no page rows");
        let late = rows.iter().rposition(|r| r.starts_with("Found: ")).unwrap();
        let code = rows[late].split("(EPSG:").nth(1).and_then(|t| t.split(')').next()).unwrap().to_string();
        assert!(matches!(submit(&mut d, late, "UTM 16", ""), CommandStep::Dispatch(l) if l == format!("RD_COORDSYS EPSG={code}")));

        // A code typed in the field still works, with nothing chosen and no new search.
        with_config(&p, || coord_sys(&mut host, ""));
        let mut d = host.started.pop().unwrap();
        assert!(matches!(submit(&mut d, 0, "", "26913"), CommandStep::Dispatch(l) if l == "RD_COORDSYS EPSG=26913"));
        // A search with no match says so and keeps the dialog.
        with_config(&p, || coord_sys(&mut host, ""));
        let mut d = host.started.pop().unwrap();
        assert!(matches!(submit(&mut d, 0, "zzzz", ""), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("No system matches 'zzzz'"))));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }
}
