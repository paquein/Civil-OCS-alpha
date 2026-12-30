// SPDX-License-Identifier: GPL-3.0-or-later
//! The built-in list of coordinate systems, with each one's name and
//! area of use, read from the WKT of `crs-definitions` (EPSG data:
//! `AREA["…"]`, `BBOX[south, west, north, east]`).
//!
//! Three questions are answered here, all headless:
//! - [`search`]: which systems match the words a user typed;
//! - [`check`]: does a coordinate land inside a system's area of use;
//! - [`suggest`]: which systems does a coordinate fit at all.
//!
//! **What a fit can and cannot say.** Coordinates alone never name one
//! system: an easting and northing that fit one UTM zone fit every UTM
//! zone. A fit therefore means "these numbers land inside this system's
//! own area, on land"; the order comes from how small that area is, how
//! common the system is, and how near the landing place is to a hint
//! (such as the computer's time zone city) when one is given.

use crate::crs::Crs;
use std::sync::OnceLock;

/// What kind of coordinates a system has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrsKind {
    /// Easting and northing.
    Projected,
    /// Longitude and latitude in degrees.
    Geographic,
}

/// A system's area of use, in degrees. `west > east` crosses the
/// antimeridian.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaBox {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl AreaBox {
    /// `(lon, lat)` is inside, or within `margin` degrees of it.
    pub fn contains(&self, lon: f64, lat: f64, margin: f64) -> bool {
        if !(lat >= self.south - margin && lat <= self.north + margin) {
            return false;
        }
        let (w, e) = (self.west - margin, self.east + margin);
        if self.west <= self.east {
            lon >= w && lon <= e
        } else {
            lon >= w || lon <= e
        }
    }

    /// Size in square degrees: a small box is a specific place.
    pub fn square_degrees(&self) -> f64 {
        let w = if self.west <= self.east { self.east - self.west } else { self.east - self.west + 360.0 };
        (self.north - self.south).max(0.0) * w.max(0.0)
    }
}

/// One system of the built-in list.
#[derive(Debug, Clone, PartialEq)]
pub struct CrsInfo {
    pub code: u32,
    /// `NAD83(CSRS) / UTM zone 13N`.
    pub name: &'static str,
    /// EPSG's words for the area of use; empty when the data has none.
    pub area: &'static str,
    pub bbox: Option<AreaBox>,
    pub kind: CrsKind,
}

impl CrsInfo {
    /// `NAD83(CSRS) / UTM zone 13N (EPSG:2957)`.
    pub fn label(&self) -> String {
        format!("{} (EPSG:{})", self.name, self.code)
    }

    /// One of the systems most projects are in: the UTM zones of WGS 84,
    /// NAD83 and NAD83(CSRS).
    pub fn is_common(&self) -> bool {
        ["WGS 84 / UTM zone ", "NAD83 / UTM zone ", "NAD83(CSRS) / UTM zone "].iter().any(|p| self.name.starts_with(p))
    }
}

/// The quoted text after `key` in `wkt` (its first or last occurrence).
fn quoted_after<'a>(wkt: &'a str, key: &str, last: bool) -> Option<&'a str> {
    let at = if last { wkt.rfind(key)? } else { wkt.find(key)? };
    let rest = &wkt[at + key.len()..];
    rest.find('"').map(|end| &rest[..end])
}

fn bbox_of(wkt: &str) -> Option<AreaBox> {
    let at = wkt.rfind("BBOX[")?;
    let rest = &wkt[at + 5..];
    let end = rest.find(']')?;
    let v: Vec<f64> = rest[..end].split(',').filter_map(|t| t.trim().parse().ok()).collect();
    match v[..] {
        [south, west, north, east] if v.iter().all(|x| x.is_finite()) => Some(AreaBox { south, west, north, east }),
        _ => None,
    }
}

fn info_of(code: u16, wkt: &'static str) -> Option<CrsInfo> {
    let (kind, name) = if wkt.starts_with("PROJCRS[") {
        (CrsKind::Projected, quoted_after(wkt, "PROJCRS[\"", false)?)
    } else if wkt.starts_with("GEOGCRS[") {
        (CrsKind::Geographic, quoted_after(wkt, "GEOGCRS[\"", false)?)
    } else {
        // Vertical, compound and geocentric systems are no drawing zone.
        return None;
    };
    Some(CrsInfo { code: u32::from(code), name, area: quoted_after(wkt, "AREA[\"", true).unwrap_or(""), bbox: bbox_of(wkt), kind })
}

/// Every projected and geographic system of the built-in list, by code.
pub fn catalog() -> &'static [CrsInfo] {
    static ALL: OnceLock<Vec<CrsInfo>> = OnceLock::new();
    ALL.get_or_init(|| (1..=u16::MAX).filter_map(|c| crs_definitions::from_code(c).and_then(|d| info_of(c, d.wkt))).collect())
}

/// The system of an EPSG code, if the list has it.
pub fn info(code: u32) -> Option<&'static CrsInfo> {
    let all = catalog();
    all.binary_search_by_key(&code, |i| i.code).ok().map(|i| &all[i])
}

/// `word` is in `hay`; a number only as a whole number (`16` is in
/// `zone 16n`, not in `epsg:32616`).
fn has_word(hay: &str, word: &str) -> bool {
    if !word.bytes().all(|b| b.is_ascii_digit()) {
        return hay.contains(word);
    }
    let b = hay.as_bytes();
    hay.match_indices(word).any(|(i, _)| {
        let before = i > 0 && b[i - 1].is_ascii_digit();
        let after = b.get(i + word.len()).is_some_and(u8::is_ascii_digit);
        !before && !after
    })
}

/// Systems matching every word of `query` (part of a name, a place, or
/// a code; case is ignored), best first: the code itself, then matches
/// in the name before matches in the area text, projected before
/// geographic, common systems first.
pub fn search(query: &str) -> Vec<&'static CrsInfo> {
    let q = query.to_lowercase().replace("epsg:", " ");
    let words: Vec<&str> = q.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let code: Option<u32> = if words.len() == 1 { words[0].parse().ok() } else { None };
    let mut hits: Vec<(u8, &'static CrsInfo)> = Vec::new();
    for i in catalog() {
        let name = format!("{} epsg:{}", i.name.to_lowercase(), i.code);
        let rank = if code == Some(i.code) {
            0
        } else if words.iter().all(|w| has_word(&name, w)) {
            1
        } else {
            let all = format!("{name} {}", i.area.to_lowercase());
            if !words.iter().all(|w| has_word(&all, w)) {
                continue;
            }
            2
        };
        hits.push((rank, i));
    }
    hits.sort_by_key(|(rank, i)| (*rank, i.kind == CrsKind::Geographic, !i.is_common(), i.code));
    hits.into_iter().map(|(_, i)| i).collect()
}

/// Where a coordinate lands in a system, and whether that is inside the
/// system's area of use.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaCheck {
    pub info: &'static CrsInfo,
    /// WGS 84 degrees; `None` when the coordinate cannot be converted.
    pub lonlat: Option<(f64, f64)>,
    /// Inside the area of use (with [`CHECK_MARGIN`]). Systems without a
    /// box in the data count as inside.
    pub inside: bool,
}

/// Degrees a coordinate may sit outside a system's box before
/// [`check`] calls it outside: zones are used a little past their edge.
pub const CHECK_MARGIN: f64 = 1.0;

/// `(x, y)` (east, north) in the system of `code`: where it lands and
/// whether that is inside the area of use. `None` for a code the list
/// does not have.
pub fn check(code: u32, x: f64, y: f64) -> Option<AreaCheck> {
    let info = info(code)?;
    let lonlat = Crs::from_epsg(code).ok().and_then(|c| c.to_lonlat(x, y).ok()).filter(|(lon, lat)| lon.is_finite() && lat.is_finite());
    let inside = match (lonlat, info.bbox) {
        (Some((lon, lat)), Some(b)) => (-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat) && b.contains(lon, lat, CHECK_MARGIN),
        (None, _) => false,
        (_, None) => true,
    };
    Some(AreaCheck { info, lonlat, inside })
}

/// `lat 50.45°N, lon 104.62°W`.
pub fn lat_lon_text(lon: f64, lat: f64) -> String {
    format!("lat {:.2}°{}, lon {:.2}°{}", lat.abs(), if lat < 0.0 { 'S' } else { 'N' }, lon.abs(), if lon < 0.0 { 'W' } else { 'E' })
}

/// A system a coordinate fits (see [`suggest`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub info: &'static CrsInfo,
    /// Where the coordinate lands, WGS 84 degrees.
    pub lon: f64,
    pub lat: f64,
    /// Lower is a better guess.
    pub score: f64,
}

/// How much less likely than a common UTM system any other system is
/// taken to be, all else equal.
const UNCOMMON: f64 = 10.0;

/// The largest box (square degrees) taken as "one place on land".
const LAND_BOX_MAX: f64 = 400.0;

/// The boxes of systems made for land only and for one place (a
/// country, a province, a state): a coordinate inside one of them is
/// plausibly on land. This keeps worldwide zones from "fitting" numbers
/// that land in mid ocean.
fn land_boxes() -> &'static [AreaBox] {
    static LAND: OnceLock<Vec<AreaBox>> = OnceLock::new();
    LAND.get_or_init(|| {
        let mut v: Vec<AreaBox> = Vec::new();
        for i in catalog() {
            let a = i.area.to_lowercase();
            if !a.contains("onshore") || a.contains("offshore") {
                continue;
            }
            if let Some(b) = i.bbox.filter(|b| b.square_degrees() <= LAND_BOX_MAX) {
                if !v.contains(&b) {
                    v.push(b);
                }
            }
        }
        v
    })
}

fn on_land(lon: f64, lat: f64) -> bool {
    land_boxes().iter().any(|b| b.contains(lon, lat, 0.0))
}

/// Great-circle distance in km between two `(lon, lat)` places.
fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la, lb) = (a.1.to_radians(), b.1.to_radians());
    let (dlat, dlon) = (lb - la, (b.0 - a.0).to_radians());
    let h = (dlat / 2.0).sin().powi(2) + la.cos() * lb.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// The projected systems `(x, y)` (east, north) fits: converted with
/// the system, the coordinate lands inside that system's own area of
/// use and plausibly on land. Best guess first: a small area of use
/// (one country's grid) before a wide one, the common UTM systems
/// before other datums, and, with `near` (lon, lat of a place the work
/// is probably close to), landing places near it first.
pub fn suggest(x: f64, y: f64, near: Option<(f64, f64)>) -> Vec<Suggestion> {
    if !(x.is_finite() && y.is_finite()) {
        return Vec::new();
    }
    let wgs = Crs::wgs84();
    let mut out: Vec<Suggestion> = Vec::new();
    for i in catalog().iter().filter(|i| i.kind == CrsKind::Projected) {
        let Some(b) = i.bbox else { continue };
        let Ok(crs) = Crs::from_epsg(i.code) else { continue };
        // Metric only: a grid in feet is no fit for a project in metres.
        if (crs.to_meter() - 1.0).abs() > 1e-9 || i.name.contains("(ft") {
            continue;
        }
        let Ok((lon, lat)) = crate::crs::transform(&crs, &wgs, x, y) else { continue };
        if !(lon.is_finite() && lat.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0) || !b.contains(lon, lat, 0.0) {
            continue;
        }
        // An inverse outside a projection's domain can give anything: the way back must agree.
        match crate::crs::transform(&wgs, &crs, lon, lat) {
            Ok((bx, by)) if (bx - x).abs() <= 1.0 && (by - y).abs() <= 1.0 => {}
            _ => continue,
        }
        if !on_land(lon, lat) {
            continue;
        }
        let far = near.map_or(1.0, |n| 1.0 + (distance_km(n, (lon, lat)) / 200.0).powi(2));
        let score = b.square_degrees().max(0.01) * if i.is_common() { 1.0 } else { UNCOMMON } * far;
        out.push(Suggestion { info: i, lon, lat, score });
    }
    out.sort_by(|a, b| a.score.total_cmp(&b.score).then(a.info.code.cmp(&b.info.code)));
    out
}

/// The few best guesses to show for `(x, y)`: up to `each` systems
/// landing nearest `near` (when given), then up to `each` of the most
/// specific fits anywhere, so work far from `near` is still offered its
/// own country's grid. No system is listed twice.
pub fn suggest_best(x: f64, y: f64, near: Option<(f64, f64)>, each: usize) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    if near.is_some() {
        out.extend(suggest(x, y, near).into_iter().take(each));
    }
    let want = each * if near.is_some() { 2 } else { 1 };
    for s in suggest(x, y, None) {
        if out.len() >= want {
            break;
        }
        if !out.iter().any(|o| o.info.code == s.info.code) {
            out.push(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic coordinates of the two real cases.
    const REGINA: (f64, f64) = (525_000.0, 5_589_000.0);
    const SALVADOR: (f64, f64) = (410_034.0, 273_896.0);
    /// Regina, as a time zone table gives it (lon, lat).
    const NEAR_REGINA: (f64, f64) = (-104.65, 50.4);

    fn codes(s: &[Suggestion]) -> Vec<u32> {
        s.iter().map(|g| g.info.code).collect()
    }

    #[test]
    fn the_list_has_names_areas_and_boxes() {
        let all = catalog();
        assert!(all.len() > 5000, "{}", all.len());
        assert!(all.windows(2).all(|w| w[0].code < w[1].code), "sorted by code");
        let es = info(5460).unwrap();
        assert_eq!(es.name, "Ocotepeque 1935 / El Salvador Lambert");
        assert_eq!(es.area, "El Salvador - onshore.");
        assert_eq!(es.bbox, Some(AreaBox { south: 13.1, west: -90.11, north: 14.44, east: -87.69 }));
        assert_eq!(es.kind, CrsKind::Projected);
        assert_eq!(es.label(), "Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)");
        assert_eq!(info(4326).unwrap().kind, CrsKind::Geographic);
        assert!(info(2957).unwrap().is_common() && info(26913).unwrap().is_common() && info(32613).unwrap().is_common());
        assert!(!es.is_common() && !info(2151).unwrap().is_common());
        // Vertical systems (5703 NAVD88 height) and unknown codes are not listed.
        assert!(info(5703).is_none() && info(1).is_none() && info(999_999).is_none());
    }

    #[test]
    fn boxes_contain_with_a_margin_and_across_the_antimeridian() {
        let b = AreaBox { south: 10.0, west: -90.0, north: 20.0, east: -80.0 };
        assert!(b.contains(-85.0, 15.0, 0.0) && !b.contains(-91.0, 15.0, 0.0) && b.contains(-90.5, 20.5, 1.0) && !b.contains(-85.0, 21.5, 1.0));
        assert_eq!(b.square_degrees(), 100.0);
        let fiji = AreaBox { south: -20.0, west: 176.0, north: -10.0, east: -178.0 };
        assert!(fiji.contains(179.0, -15.0, 0.0) && fiji.contains(-179.0, -15.0, 0.0) && !fiji.contains(0.0, -15.0, 0.0));
        assert_eq!(fiji.square_degrees(), 60.0);
    }

    #[test]
    fn search_finds_names_places_and_codes() {
        let found = |q: &str| search(q).iter().map(|i| i.code).collect::<Vec<_>>();
        assert_eq!(found("Salvador")[0], 5460, "the name before area-only matches");
        assert!(found("salvador").contains(&32616), "UTM 16N names El Salvador in its area text");
        let utm16 = found("UTM 16");
        assert_eq!(utm16[..3], [3160, 26916, 32616], "common systems first: {utm16:?}");
        assert!(!utm16.contains(&32613) && !utm16.contains(&2957), "16 is a whole number: {utm16:?}");
        assert_eq!(found("26913"), [26913]);
        assert_eq!(found("EPSG:26913"), [26913]);
        assert_eq!(found("utm 13n csrs")[0], 2957);
        assert!(found("saskatchewan").contains(&2957));
        assert!(found("").is_empty() && found("  ").is_empty() && found("no such system anywhere").is_empty());
    }

    #[test]
    fn regina_fits_utm_13n_and_is_suggested_near_regina() {
        let all = codes(&suggest(REGINA.0, REGINA.1, None));
        for c in [26913, 2957, 32613] {
            assert!(all.contains(&c), "EPSG:{c} fits Regina");
        }
        assert!(!all.contains(&5460), "El Salvador Lambert is no fit for Regina");
        let near = suggest(REGINA.0, REGINA.1, Some(NEAR_REGINA));
        assert_eq!(codes(&near)[..3], [2957, 26913, 32613], "the common UTM 13N systems first");
        assert!((near[0].lat - 50.45).abs() < 0.05 && (near[0].lon + 104.65).abs() < 0.05, "{:?}", near[0]);
        let best = codes(&suggest_best(REGINA.0, REGINA.1, Some(NEAR_REGINA), 4));
        assert_eq!(best[..3], [2957, 26913, 32613]);
        assert!(best.len() <= 8 && best.iter().all(|c| best.iter().filter(|d| *d == c).count() == 1), "{best:?}");
    }

    #[test]
    fn el_salvador_fits_its_lambert_and_not_utm_16n() {
        let all = suggest(SALVADOR.0, SALVADOR.1, None);
        assert_eq!(all[0].info.code, 5460, "the most specific fit");
        assert!((all[0].lat - 13.58).abs() < 0.05 && (all[0].lon + 89.83).abs() < 0.05, "{:?}", all[0]);
        // In UTM 16N these numbers are in the Pacific at 2.5°N: not a fit.
        assert!(!codes(&all).contains(&32616) && !codes(&all).contains(&26916));
        for c in [26913, 2957, 32613] {
            assert!(!codes(&all).contains(&c), "EPSG:{c} is no fit for El Salvador");
        }
        // Offered even when the computer is in Regina.
        let best = codes(&suggest_best(SALVADOR.0, SALVADOR.1, Some(NEAR_REGINA), 4));
        assert!(best.contains(&5460), "{best:?}");
        assert_eq!(codes(&suggest_best(SALVADOR.0, SALVADOR.1, None, 4))[0], 5460);
    }

    #[test]
    fn fits_are_metric_and_bad_numbers_fit_nothing() {
        for s in suggest(SALVADOR.0, SALVADOR.1, None) {
            assert!(!s.info.name.contains("(ft"), "{}", s.info.name);
        }
        assert!(suggest(f64::NAN, 0.0, None).is_empty() && suggest(1e30, 1e30, None).is_empty());
    }

    #[test]
    fn check_tells_inside_from_outside() {
        let ok = check(2957, REGINA.0, REGINA.1).unwrap();
        assert!(ok.inside);
        let (lon, lat) = ok.lonlat.unwrap();
        assert_eq!(lat_lon_text(lon, lat), "lat 50.45°N, lon 104.65°W");
        assert!(check(5460, SALVADOR.0, SALVADOR.1).unwrap().inside);
        // The real case: Regina coordinates in a project set to El Salvador Lambert.
        let bad = check(5460, REGINA.0, REGINA.1).unwrap();
        assert!(!bad.inside && bad.info.area == "El Salvador - onshore.", "{bad:?}");
        assert!(!check(2957, SALVADOR.0, SALVADOR.1).unwrap().inside);
        // A little past a zone's edge is still inside; unknown codes give nothing.
        let (x, y) = Crs::from_epsg(2957).unwrap().from_lonlat(-101.5, 50.0).unwrap();
        assert!(check(2957, x, y).unwrap().inside);
        assert!(check(999_999, 0.0, 0.0).is_none());
    }
}
