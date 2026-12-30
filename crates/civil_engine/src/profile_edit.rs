// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing a design profile's PVIs one at a time (Civil 3D's Profile Layout
//! Tools: Insert PVI, Delete PVI, Move PVI, a curve per PVI). Road has no
//! such tools. Each edit returns the new PVI list, checked with
//! `Profile::build` (curves must fit between their neighbours), or an
//! `EditError` that leaves the profile as it was. Stations are internal;
//! `EditError::message` writes them the caller's way (displayed stations).

use crate::profile::{Profile, ProfileIssue, Pvi, VCurve};

/// Two PVIs closer than this (m) are the same station.
pub const SAME_STATION: f64 = 0.001;

/// Why an edit was refused; stations are internal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditError {
    Empty,
    NoSuchPvi,
    Duplicate(f64),
    PassesPrevious { station: f64, previous: f64 },
    PassesNext { station: f64, next: f64 },
    KeepTwo,
    EndCurve,
    /// The result isn't a valid profile (a curve no longer fits, …).
    Profile(ProfileIssue),
    /// An inserted PVI leaves a neighbour's curve no room.
    NoRoom(ProfileIssue),
}

impl EditError {
    /// The message, with stations written by `show`.
    pub fn message(&self, show: &dyn Fn(f64) -> String) -> String {
        match *self {
            Self::Empty => "The profile has no PVIs".into(),
            Self::NoSuchPvi => "No such PVI".into(),
            Self::Duplicate(s) => format!("There is already a PVI at {}", show(s)),
            Self::PassesPrevious { station, previous } => format!("Station {} would pass the previous PVI at {}", show(station), show(previous)),
            Self::PassesNext { station, next } => format!("Station {} would pass the next PVI at {}", show(station), show(next)),
            Self::KeepTwo => "A profile needs at least 2 PVIs".into(),
            Self::EndCurve => "The first and last PVIs can't have a curve".into(),
            Self::Profile(p) => p.message(show),
            Self::NoRoom(p) => format!("{} (the new PVI leaves no room for a neighbour's curve)", p.message(show)),
        }
    }
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message(&crate::profile::plain_station))
    }
}

type EditResult = std::result::Result<Vec<Pvi>, EditError>;

fn checked(pvis: Vec<Pvi>) -> EditResult {
    Profile::build(&pvis).map_err(EditError::Profile)?;
    Ok(pvis)
}

/// Index of the PVI nearest `station`.
pub fn nearest(pvis: &[Pvi], station: f64) -> Option<usize> {
    (0..pvis.len()).min_by(|&a, &b| (pvis[a].station - station).abs().total_cmp(&(pvis[b].station - station).abs()))
}

/// Insert a PVI (no curve) at `station`, `elevation`: between its neighbours
/// when it is between the profile's ends, the new first or last PVI when it
/// is past one of them (the profile extends). A station within 1 mm of an
/// existing PVI, an end included, is a [`EditError::Duplicate`].
pub fn insert(pvis: &[Pvi], station: f64, elevation: f64) -> EditResult {
    if pvis.is_empty() {
        return Err(EditError::Empty);
    }
    if !station.is_finite() {
        return Err(EditError::Profile(ProfileIssue::BadStation(station)));
    }
    if !elevation.is_finite() {
        return Err(EditError::Profile(ProfileIssue::BadElevation(station)));
    }
    // An existing PVI within 1 mm is that PVI, the ends included: a click on
    // an end stays "already a PVI" rather than a new end next to it.
    if let Some(q) = pvis.iter().find(|q| (q.station - station).abs() < SAME_STATION) {
        return Err(EditError::Duplicate(q.station));
    }
    // Past either end it becomes the new first or last PVI, extending the
    // profile; the new end has no curve. Whether a station is on the
    // alignment at all is the caller's check: this does not know it.
    let at = pvis.iter().position(|q| q.station > station).unwrap_or(pvis.len());
    let mut out = pvis.to_vec();
    out.insert(at, Pvi::new(station, elevation));
    checked(out).map_err(|e| match e {
        EditError::Profile(p) => EditError::NoRoom(p),
        e => e,
    })
}

/// Delete PVI `i`; the profile keeps at least 2 (Civil 3D deletes ends too).
/// A new end PVI loses its curve.
pub fn delete(pvis: &[Pvi], i: usize) -> EditResult {
    if i >= pvis.len() {
        return Err(EditError::NoSuchPvi);
    }
    if pvis.len() <= 2 {
        return Err(EditError::KeepTwo);
    }
    let mut out = pvis.to_vec();
    out.remove(i);
    let n = out.len();
    out[0].curve = None;
    out[n - 1].curve = None;
    checked(out)
}

/// Move PVI `i` to `station`, `elevation`, without passing its neighbours'
/// stations (it keeps its curve).
pub fn move_to(pvis: &[Pvi], i: usize, station: f64, elevation: f64) -> EditResult {
    if i >= pvis.len() {
        return Err(EditError::NoSuchPvi);
    }
    if i > 0 && station <= pvis[i - 1].station + SAME_STATION {
        return Err(EditError::PassesPrevious { station, previous: pvis[i - 1].station });
    }
    if i + 1 < pvis.len() && station >= pvis[i + 1].station - SAME_STATION {
        return Err(EditError::PassesNext { station, next: pvis[i + 1].station });
    }
    let mut out = pvis.to_vec();
    out[i].station = station;
    out[i].elevation = elevation;
    checked(out)
}

/// Set (or with `None` clear) the curve at PVI `i`; not at the ends.
pub fn set_curve(pvis: &[Pvi], i: usize, curve: Option<VCurve>) -> EditResult {
    if i >= pvis.len() {
        return Err(EditError::NoSuchPvi);
    }
    if curve.is_some() && (i == 0 || i + 1 == pvis.len()) {
        return Err(EditError::EndCurve);
    }
    let mut out = pvis.to_vec();
    out[i].curve = curve;
    checked(out)
}

/// Civil 3D's Free Vertical Curve (through point): the length of the
/// symmetric curve at a PVI `pvi` (station, elevation) between grades `g1`
/// and `g2` that passes through `pt` (station, elevation). Circular curves
/// take the same length: their elevations are the parabola through the
/// same tangent points (see `VCurve::Circular`).
///
/// With `D` the point's distance from the PVI and `e` its height above the
/// nearer tangent, the curve's offset from that tangent there is
/// `A (h - D)² / 4h` (`A = g2 - g1`, `h = L/2`), growing with `h` from 0 at
/// `h = D` (the point at BVC/EVC). So `h = D + 2r + 2√(r (D + r))`,
/// `r = e/A`: the root keeping the point inside BVC..EVC, and the only one.
/// Refused without a grade change, for a point on the far side of the
/// tangents (above a crest's, below a sag's) or on the PVI itself.
pub fn curve_length_through(g1: f64, g2: f64, pvi: (f64, f64), pt: (f64, f64)) -> crate::Result<f64> {
    let a = g2 - g1;
    if a.abs() < 1e-9 {
        return Err(crate::Error("The grades either side of the PVI are the same: no curve to fit.".into()));
    }
    let d = pt.0 - pvi.0;
    let tangent = pvi.1 + if d < 0.0 { g1 } else { g2 } * d;
    let r = (pt.1 - tangent) / a;
    if r < -1e-9 {
        let side = if a < 0.0 { "above the tangents of this crest" } else { "below the tangents of this sag" };
        return Err(crate::Error(format!("The point is {side}: no curve there passes through it.")));
    }
    let (d, r) = (d.abs(), r.max(0.0));
    let h = d + 2.0 * r + 2.0 * (r * (d + r)).sqrt();
    if h < 1e-6 {
        return Err(crate::Error("The point is the PVI itself: give a point off the tangents.".into()));
    }
    Ok(2.0 * h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg() -> Vec<Pvi> {
        // The #62 smoke profile: 1000:100, 1150:103 (L 40), 1300:100 (L 40), 1400:107.
        let l40 = Some(VCurve::Parabola { length: Some(40.0), k: None });
        vec![Pvi::new(1000.0, 100.0), Pvi { curve: l40, ..Pvi::new(1150.0, 103.0) }, Pvi { curve: l40, ..Pvi::new(1300.0, 100.0) }, Pvi::new(1400.0, 107.0)]
    }

    #[test]
    fn inserting() {
        let p = insert(&fg(), 1220.0, 101.5).unwrap();
        assert_eq!(p.iter().map(|q| q.station).collect::<Vec<_>>(), [1000.0, 1150.0, 1220.0, 1300.0, 1400.0]);
        assert_eq!((p[2].elevation, p[2].curve), (101.5, None));
        // Past either end the profile extends by a new, curve-free end PVI.
        let p = insert(&fg(), 999.0, 100.5).unwrap();
        assert_eq!(p.iter().map(|q| q.station).collect::<Vec<_>>(), [999.0, 1000.0, 1150.0, 1300.0, 1400.0]);
        assert_eq!((p[0].elevation, p[0].curve), (100.5, None));
        let p = insert(&fg(), 1450.0, 106.0).unwrap();
        assert_eq!(p.last().map(|q| (q.station, q.elevation, q.curve)), Some((1450.0, 106.0, None)));
        // An end PVI within 1 mm is that PVI, not a new end beside it.
        assert_eq!(insert(&fg(), 1399.9995, 100.0).unwrap_err(), EditError::Duplicate(1400.0));
        assert!(insert(&fg(), 1150.0005, 100.0).is_err(), "within 1 mm");
        // Too close to the 40 m curve at 1150: its tangent to the new PVI is shorter than half of it.
        assert!(insert(&fg(), 1160.0, 103.0).is_err());
    }

    #[test]
    fn deleting() {
        assert_eq!(nearest(&fg(), 1240.0), Some(2));
        assert_eq!(nearest(&fg(), 1210.0), Some(1));
        let p = delete(&fg(), 2).unwrap();
        assert_eq!(p.iter().map(|q| q.station).collect::<Vec<_>>(), [1000.0, 1150.0, 1400.0]);
        // Ends can go while 2 remain; the new end loses its curve.
        let p = delete(&fg(), 0).unwrap();
        assert_eq!((p[0].station, p[0].curve), (1150.0, None));
        let two = delete(&delete(&fg(), 1).unwrap(), 1).unwrap();
        assert_eq!(two.len(), 2);
        assert!(delete(&two, 0).is_err(), "keep 2");
    }

    #[test]
    fn moving() {
        let p = move_to(&fg(), 1, 1160.0, 104.0).unwrap();
        assert_eq!((p[1].station, p[1].elevation, p[1].curve.is_some()), (1160.0, 104.0, true));
        assert!(move_to(&fg(), 1, 1300.0, 104.0).is_err() && move_to(&fg(), 1, 1000.0, 104.0).is_err(), "neighbour stations");
        // Between its neighbours but too close for the curves: 1150's EVC is 1170, 1175's BVC would be 1155.
        assert!(move_to(&fg(), 2, 1175.0, 100.0).is_err());
    }

    #[test]
    fn curves() {
        let p = set_curve(&fg(), 1, Some(VCurve::Parabola { length: Some(60.0), k: None })).unwrap();
        assert_eq!(p[1].curve, Some(VCurve::Parabola { length: Some(60.0), k: None }));
        let p = set_curve(&p, 1, None).unwrap();
        assert_eq!(p[1].curve, None);
        // K 100 on a 4% change is 400 m: it overlaps the next curve.
        assert!(set_curve(&fg(), 1, Some(VCurve::Parabola { length: None, k: Some(100.0) })).is_err());
        assert!(set_curve(&fg(), 0, Some(VCurve::Parabola { length: Some(10.0), k: None })).is_err());
        assert!(set_curve(&fg(), 2, Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 })).is_ok());
        assert!(set_curve(&fg(), 2, Some(VCurve::Circular { length: None, radius: Some(1000.0) })).is_ok());
    }

    #[test]
    fn messages_name_stations_the_callers_way() {
        let show = |s: f64| format!("<{s}>");
        assert_eq!(insert(&fg(), 1150.0005, 1.0).unwrap_err().message(&show), "There is already a PVI at <1150>");
        assert_eq!(move_to(&fg(), 1, 1310.0, 1.0).unwrap_err().message(&show), "Station <1310> would pass the next PVI at <1300>");
        let e = set_curve(&fg(), 1, Some(VCurve::Parabola { length: None, k: Some(100.0) })).unwrap_err();
        assert_eq!(e, EditError::Profile(ProfileIssue::Overlap(1150.0)));
        assert_eq!(e.to_string(), "The vertical curve at station 1150.000 overlaps the next or previous one");
    }
}

// Whole-profile operations (Civil 3D's Copy Profile Data, Raise/Lower
// PVIs, offset profiles, Create Profile from File).

/// A part of a profile cut out by [`cut`].
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub pvis: Vec<Pvi>,
    /// Stations of the PVIs whose curves crossed a cut and were dropped.
    pub dropped: Vec<f64>,
}

/// The part of a profile from `from` to `to` (internal stations; `None` or
/// outside the profile is its own end). A cut becomes an end PVI on the
/// profile's elevation there (on a curve, the curve's). As Civil 3D keeps
/// what is inside: curves wholly inside are kept, curves crossing a cut are
/// dropped (their PVIs stay).
pub fn cut(pvis: &[Pvi], from: Option<f64>, to: Option<f64>) -> crate::Result<Cut> {
    let prof = Profile::new(pvis)?;
    let (a, b) = (prof.start(), prof.end());
    let from = from.filter(|f| *f > a + SAME_STATION);
    let to = to.filter(|t| *t < b - SAME_STATION);
    let (lo, hi) = (from.unwrap_or(a), to.unwrap_or(b));
    if hi - lo < SAME_STATION {
        return crate::err(format!("The range {} to {} has no length on the profile ({} to {})", plain(lo), plain(hi), plain(a), plain(b)));
    }
    let range_of = |st: f64| {
        prof.elements.iter().find_map(|e| match *e {
            crate::profile::Element::Parabola { pvi, lin, lout, .. } if (pvi.0 - st).abs() < 1e-9 => Some((pvi.0 - lin, pvi.0 + lout)),
            _ => None,
        })
    };
    let at = |s: f64| prof.elevation_at(s).ok_or_else(|| crate::Error(format!("The profile has no elevation at {}", plain(s))));
    let mut out = Vec::new();
    let mut dropped = Vec::new();
    if let Some(f) = from {
        out.push(Pvi::new(f, at(f)?));
    }
    for p in pvis {
        if (from.is_some() && p.station <= lo + SAME_STATION) || (to.is_some() && p.station >= hi - SAME_STATION) {
            continue;
        }
        let mut q = *p;
        if q.curve.is_some() {
            if let Some((s0, s1)) = range_of(q.station) {
                if s0 < lo - 1e-9 || s1 > hi + 1e-9 {
                    q.curve = None;
                    dropped.push(q.station);
                }
            }
        }
        out.push(q);
    }
    if let Some(t) = to {
        out.push(Pvi::new(t, at(t)?));
    }
    // Ends carry no curves.
    if let Some(f) = out.first_mut() {
        f.curve = None;
    }
    if let Some(l) = out.last_mut() {
        l.curve = None;
    }
    Profile::new(&out)?;
    Ok(Cut { pvis: out, dropped })
}

fn plain(s: f64) -> String {
    crate::profile::plain_station(s)
}

/// Raise (or with a negative `dz` lower) the PVIs from `from` to `to`
/// (internal stations, inclusive; `None` is open), Civil 3D's Raise/Lower
/// PVIs. Returns the PVIs and how many moved.
pub fn raise(pvis: &[Pvi], dz: f64, from: Option<f64>, to: Option<f64>) -> (Vec<Pvi>, usize) {
    let inside = |s: f64| from.is_none_or(|f| s >= f - SAME_STATION) && to.is_none_or(|t| s <= t + SAME_STATION);
    let mut n = 0;
    let out = pvis
        .iter()
        .map(|p| {
            let mut q = *p;
            if inside(q.station) {
                q.elevation += dz;
                n += 1;
            }
            q
        })
        .collect();
    (out, n)
}

/// The PVIs of a profile `dz` above `parent`'s, with the same curves.
pub fn offset_pvis(parent: &[Pvi], dz: f64) -> Vec<Pvi> {
    raise(parent, dz, None, None).0
}

/// A row of a profile file: displayed station, elevation, curve length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FileRow {
    pub station: f64,
    pub elevation: f64,
    pub curve: Option<f64>,
}

/// Read a profile file (Civil 3D's Create Profile from File): rows of
/// station, elevation and an optional curve length, separated by commas,
/// semicolons, tabs or spaces. Stations may have a `+` (`1+250.5`). Blank
/// lines and `#` comments are skipped, and so is a first line that isn't
/// numbers (a header). A bad row is an error naming its line.
pub fn parse_profile_file(text: &str) -> crate::Result<Vec<FileRow>> {
    let mut out: Vec<FileRow> = Vec::new();
    let mut first = true;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = if line.contains(',') {
            line.split(',').map(str::trim).collect()
        } else if line.contains(';') {
            line.split(';').map(str::trim).collect()
        } else if line.contains('\t') {
            line.split('\t').map(str::trim).collect()
        } else {
            line.split_whitespace().collect()
        };
        let num = |t: &str| t.parse::<f64>().ok().filter(|v| v.is_finite());
        let station = fields.first().and_then(|t| num(&t.replace('+', "")));
        let was_first = std::mem::replace(&mut first, false);
        let Some(station) = station else {
            if was_first {
                continue; // a header
            }
            return crate::err(format!("line {}: '{}' is not a station", i + 1, fields.first().unwrap_or(&"")));
        };
        let Some(elevation) = fields.get(1).and_then(|t| num(t)) else {
            return crate::err(format!("line {}: '{}' is not an elevation", i + 1, fields.get(1).unwrap_or(&"")));
        };
        let curve = match fields.get(2).filter(|t| !t.is_empty()) {
            None => None,
            Some(t) => match num(t) {
                Some(l) if l > 0.0 => Some(l),
                Some(0.0) => None,
                _ => return crate::err(format!("line {}: '{t}' is not a curve length", i + 1)),
            },
        };
        if fields.len() > 3 {
            return crate::err(format!("line {}: {} values; write station, elevation[, curve length]", i + 1, fields.len()));
        }
        if let Some(prev) = out.last() {
            if station <= prev.station {
                return crate::err(format!("line {}: station {} is not after {}", i + 1, plain(station), plain(prev.station)));
            }
        }
        out.push(FileRow { station, elevation, curve });
    }
    if out.len() < 2 {
        return crate::err("The file needs at least two rows of station, elevation");
    }
    Ok(out)
}

#[cfg(test)]
mod whole_tests {
    use super::*;

    fn curve(l: f64) -> Option<VCurve> {
        Some(VCurve::Parabola { length: Some(l), k: None })
    }

    /// 0:100, 100:102 (L 40: 80–120), 200:101, 300:103 (L 40: 280–320), 400:100.
    fn sample() -> Vec<Pvi> {
        vec![
            Pvi::new(0.0, 100.0),
            Pvi { curve: curve(40.0), ..Pvi::new(100.0, 102.0) },
            Pvi::new(200.0, 101.0),
            Pvi { curve: curve(40.0), ..Pvi::new(300.0, 103.0) },
            Pvi::new(400.0, 100.0),
        ]
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    #[test]
    fn copy_whole_and_a_range() {
        let whole = cut(&sample(), None, None).unwrap();
        assert_eq!(whole.pvis, sample());
        assert!(whole.dropped.is_empty());
        // Ranges past the ends are the ends.
        assert_eq!(cut(&sample(), Some(-50.0), Some(500.0)).unwrap().pvis, sample());

        // From 90 (inside the first curve) to 350 (on the last tangent).
        let c = cut(&sample(), Some(90.0), Some(350.0)).unwrap();
        let st: Vec<f64> = c.pvis.iter().map(|p| p.station).collect();
        assert_eq!(st, [90.0, 100.0, 200.0, 300.0, 350.0]);
        // The cut PVI is on the curve: 102 − 20·0.02 + 0.02·10 − 0.03·10²/80.
        close(c.pvis[0].elevation, 101.7625);
        close(c.pvis[4].elevation, 101.5);
        assert_eq!(c.dropped, [100.0]);
        assert_eq!(c.pvis[1].curve, None);
        // The curve wholly inside stays.
        assert_eq!(c.pvis[3].curve, curve(40.0));
        // Inside the copy the profile is unchanged where its curves are kept.
        let (old, new) = (Profile::new(&sample()).unwrap(), Profile::new(&c.pvis).unwrap());
        for s in [150.0, 290.0, 310.0, 340.0] {
            close(new.elevation_at(s).unwrap(), old.elevation_at(s).unwrap());
        }
        // A cut at a PVI station: no extra PVI.
        let c = cut(&sample(), Some(200.0), None).unwrap();
        assert_eq!(c.pvis.iter().map(|p| p.station).collect::<Vec<_>>(), [200.0, 300.0, 400.0]);
        assert!(cut(&sample(), Some(300.0), Some(300.0)).is_err());
    }

    #[test]
    fn raise_in_a_range() {
        let (p, n) = raise(&sample(), 0.5, Some(100.0), Some(300.0));
        assert_eq!(n, 3);
        let z: Vec<f64> = p.iter().map(|q| q.elevation).collect();
        assert_eq!(z, [100.0, 102.5, 101.5, 103.5, 100.0]);
        assert_eq!(p[1].curve, curve(40.0));
        let (all, n) = raise(&sample(), -1.0, None, None);
        assert_eq!((n, all[4].elevation), (5, 99.0));
        assert_eq!(offset_pvis(&sample(), -0.072)[2].elevation, 101.0 - 0.072);
        // The offset keeps the curves, so it is the parent moved down everywhere.
        let (a, b) = (Profile::new(&sample()).unwrap(), Profile::new(&offset_pvis(&sample(), -0.072)).unwrap());
        for s in [10.0, 95.0, 118.0, 305.0] {
            close(b.elevation_at(s).unwrap(), a.elevation_at(s).unwrap() - 0.072);
        }
    }

    #[test]
    fn profile_files() {
        let rows = parse_profile_file("Station,Elevation,Curve\n0+000,100.0\n0+100, 102.0 ,40\n\n# a comment\n0+200,101,0\n").unwrap();
        assert_eq!(rows, [
            FileRow { station: 0.0, elevation: 100.0, curve: None },
            FileRow { station: 100.0, elevation: 102.0, curve: Some(40.0) },
            FileRow { station: 200.0, elevation: 101.0, curve: None },
        ]);
        for text in ["1+000;100\n1+050.5;101", "1000\t100\n1050.5\t101", "1000 100\n1050.5   101  "] {
            let r = parse_profile_file(text).unwrap();
            assert_eq!((r[0].station, r[1].station, r[1].elevation), (1000.0, 1050.5, 101.0), "{text:?}");
        }
        let e = |t: &str| parse_profile_file(t).unwrap_err().to_string();
        assert_eq!(e("sta,z\n0,100\n1x0,101\n"), "line 3: '1x0' is not a station");
        assert_eq!(e("0,100\n10,abc\n"), "line 2: 'abc' is not an elevation");
        assert_eq!(e("0,100\n10,101,-5\n"), "line 2: '-5' is not a curve length");
        assert_eq!(e("0,100\n10,101\n5,102\n"), "line 3: station 5.000 is not after 10.000");
        assert_eq!(e("0,100\n"), "The file needs at least two rows of station, elevation");
    }
}
