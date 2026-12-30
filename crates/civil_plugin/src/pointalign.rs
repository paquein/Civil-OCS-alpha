// SPDX-License-Identifier: GPL-3.0-or-later
//! Where `RD_POINTALIGN` puts points (Civil 3D's Points → Alignment):
//! station lists along an alignment and the points at offsets from them.
//! Stations are worked out as internal (continuous) stations, so station
//! equations, even ones that step back, keep them in order.

use civil_engine::alignment::{Alignment, Side};
use civil_engine::Point;

use crate::draw::{format_station, key_point_code};

/// A place along the alignment: internal station and, for geometry points,
/// its code (PC, PT, …).
pub type At = (f64, Option<&'static str>);

const SAME: f64 = 1e-6;

/// The most points one run may place.
const MAX_POINTS: usize = 1_000_000;

fn ends(a: &Alignment) -> (f64, f64) {
    let s0 = a.internal_start();
    (s0, s0 + a.length)
}

fn sorted(mut v: Vec<At>) -> Vec<At> {
    v.sort_by(|x, y| x.0.total_cmp(&y.0));
    v.dedup_by(|x, y| (x.0 - y.0).abs() < SAME);
    v
}

/// The start, every multiple of `step` in displayed stations (as station
/// labels are placed), and the end.
pub fn every(a: &Alignment, step: f64) -> Result<Vec<At>, String> {
    if !(step > 0.0 && step.is_finite()) {
        return Err(format!("EVERY={step}: needs a positive distance"));
    }
    let (s0, s1) = ends(a);
    if a.length / step > 1e6 {
        return Err(format!("EVERY={step}: that is more than a million points"));
    }
    // Regions between equations, in internal stations.
    let mut cuts: Vec<f64> = a.station_equations.iter().map(|e| e.sta_internal).filter(|x| *x > s0 + SAME && *x < s1 - SAME).collect();
    cuts.insert(0, s0);
    cuts.push(s1);
    let mut out = vec![(s0, None), (s1, None)];
    for w in cuts.windows(2) {
        let (ia, ib) = (w[0], w[1]);
        let da = a.internal_to_station(ia);
        let mut m = (da / step).ceil() * step;
        while m < da + (ib - ia) + SAME {
            let i = ia + (m - da);
            if i <= s1 + SAME {
                out.push((i.min(s1), None));
            }
            m += step;
        }
    }
    Ok(sorted(out))
}

/// `n` equal parts: n + 1 stations from start to end.
pub fn divide(a: &Alignment, n: usize) -> Result<Vec<At>, String> {
    if n == 0 || n > 1_000_000 {
        return Err(format!("DIVIDE={n}: needs 1 to 1000000 parts"));
    }
    let (s0, _) = ends(a);
    Ok((0..=n).map(|k| (s0 + a.length * k as f64 / n as f64, None)).collect())
}

/// Displayed stations `1+050,1100.5,…`; refused when one is not on the
/// alignment (before its start, past its end, or in a station equation's gap).
pub fn at_list(a: &Alignment, text: &str) -> Result<Vec<At>, String> {
    let (s0, s1) = ends(a);
    let mut out = Vec::new();
    for t in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let s: f64 = t.replace('+', "").parse().ok().filter(|v: &f64| v.is_finite()).ok_or_else(|| format!("'{t}' is not a station"))?;
        let i = a.station_to_internal(s);
        if i < s0 - SAME || i > s1 + SAME || (a.internal_to_station(i) - s).abs() > 1e-6 {
            return Err(format!("Station {} is not on '{}' ({} to {})", format_station(s, 2), a.name.as_deref().unwrap_or(""), format_station(a.sta_start, 2), format_station(a.sta_end(), 2)));
        }
        out.push((i.clamp(s0, s1), None));
    }
    if out.is_empty() {
        return Err("AT= needs one or more stations".into());
    }
    Ok(out)
}

/// The geometry points: the start (BEG), every point where one element
/// ends and the next starts (PC, PT, TS, SC, …), and the end (END).
pub fn geometry(a: &Alignment) -> Vec<At> {
    let (s0, s1) = ends(a);
    let mut out = vec![(s0, Some("BEG"))];
    for w in a.elements.windows(2) {
        out.push((a.station_to_internal(w[1].sta_start()), Some(key_point_code(&w[0], &w[1]))));
    }
    out.push((s1, Some("END")));
    out
}

/// One new point: plan position, displayed station, offset, description.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub at: Point,
    pub internal: f64,
    pub station: f64,
    pub offset: f64,
    pub desc: String,
}

/// A point per station per offset (right positive). The description is
/// `desc` when given, else "<code> <station>" for geometry points or
/// "<station>", with " L3.600" / " R3.600" off the centreline.
pub fn place(a: &Alignment, at: &[At], offsets: &[f64], desc: Option<&str>) -> Result<Vec<Placed>, String> {
    // Stations and offsets each pass their own limit, but together they
    // multiply: a million stations at ten offsets is ten million points.
    if at.len().saturating_mul(offsets.len()) > MAX_POINTS {
        return Err(format!("{} at {} is more than {MAX_POINTS} points; use fewer of either", civil_engine::format::plural(at.len(), "station"), civil_engine::format::plural(offsets.len(), "offset")));
    }
    let mut out = Vec::new();
    for &(i, code) in at {
        let station = a.internal_to_station(i);
        let (p, right) = a.orthogonal_at_station(station, Side::Right).map_err(|e| e.to_string())?;
        for &o in offsets {
            let side = if o > 0.0 { format!(" R{:.3}", o) } else if o < 0.0 { format!(" L{:.3}", -o) } else { String::new() };
            let d = match (desc, code) {
                (Some(d), _) => d.to_owned(),
                (None, Some(c)) => format!("{c} {}{side}", format_station(station, 2)),
                (None, None) => format!("{}{side}", format_station(station, 2)),
            };
            out.push(Placed { at: Point::new(p.n + o * right.n, p.e + o * right.e), internal: i, station, offset: o, desc: d });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::StaEquationData;
    use civil_engine::alignment::AlignmentData;

    /// North 300 m from the origin, starting at station `start`.
    fn north(start: f64, eqs: Vec<StaEquationData>) -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), None)];
        Alignment::new(&AlignmentData { sta_start: Some(start), coord_geom: from_pis(&pis).unwrap(), sta_equations: eqs, ..Default::default() }).unwrap()
    }

    fn shown(a: &Alignment, v: &[At]) -> Vec<f64> {
        v.iter().map(|x| (a.internal_to_station(x.0) * 1000.0).round() / 1000.0).collect()
    }

    #[test]
    fn every_from_a_start_that_is_not_a_multiple() {
        let a = north(1003.0, vec![]);
        assert_eq!(shown(&a, &every(&a, 50.0).unwrap()), [1003.0, 1050.0, 1100.0, 1150.0, 1200.0, 1250.0, 1300.0, 1303.0]);
        // A station equation (1+100 back = 2+020 ahead): multiples on each side of it.
        let eq = StaEquationData { sta_back: 1100.0, sta_ahead: 2020.0, sta_internal: None, desc: None };
        let a = north(1003.0, vec![eq]);
        assert_eq!(shown(&a, &every(&a, 50.0).unwrap()), [1003.0, 1050.0, 2020.0, 2050.0, 2100.0, 2150.0, 2200.0, 2223.0]);
        // (1+100 back is where the equation is: the same place as 2+020 ahead, shown as that.)
        assert!(every(&a, 0.0).is_err());
    }

    #[test]
    fn divide_and_at() {
        let a = north(1000.0, vec![]);
        assert_eq!(shown(&a, &divide(&a, 3).unwrap()), [1000.0, 1100.0, 1200.0, 1300.0]);
        assert!(divide(&a, 0).is_err());
        // AT with an equation: stations on both sides of it; the gap and off the ends refused.
        let eq = StaEquationData { sta_back: 1100.0, sta_ahead: 2020.0, sta_internal: None, desc: None };
        let a = north(1000.0, vec![eq]);
        let v = at_list(&a, "1+050, 2+050,2120.5").unwrap();
        assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), [1050.0, 1130.0, 1200.5]);
        assert!(at_list(&a, "1+500").unwrap_err().contains("not on"), "in the gap");
        assert!(at_list(&a, "0+900").is_err() && at_list(&a, "2+300").is_err() && at_list(&a, "x").is_err());
    }

    #[test]
    fn offsets_and_descriptions() {
        let a = north(1000.0, vec![]);
        let v = place(&a, &every(&a, 100.0).unwrap()[1..2], &[-3.6, 0.0, 3.6], None).unwrap();
        // Northbound: right is east.
        assert_eq!(v.iter().map(|p| (p.at.n, p.at.e)).collect::<Vec<_>>(), [(100.0, -3.6), (100.0, 0.0), (100.0, 3.6)]);
        assert_eq!(v.iter().map(|p| p.desc.as_str()).collect::<Vec<_>>(), ["1+100.00 L3.600", "1+100.00", "1+100.00 R3.600"]);
        assert_eq!(place(&a, &[(a.internal_start(), None)], &[0.0], Some("CL")).unwrap()[0].desc, "CL");
        // Stations times offsets is limited too, before any point is made.
        let many = divide(&a, 1_000_000).unwrap();
        assert!(place(&a, &many, &[1.0, 2.0], None).unwrap_err().contains("more than"));
        // Geometry points: BEG, the PC/PT of a curve, END.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), Some(100.0)), Pi::new(Point::new(300.0, 300.0), None)];
        let c = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let g = place(&c, &geometry(&c), &[0.0], None).unwrap();
        assert_eq!(g.iter().map(|p| p.desc.as_str()).collect::<Vec<_>>(), ["BEG 1+000.00", "PC 1+200.00", "PT 1+357.08", "END 1+557.08"]);
    }
}
