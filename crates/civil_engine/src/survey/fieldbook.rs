// SPDX-License-Identifier: GPL-3.0-or-later
//! Traverse imports: the field book CSV and the course table (also the
//! typed `COURSES=` list).
//!
//! **Field book** (a header row naming the columns, any order, any case):
//! `setup, bs, fs, ha, za, sd, hi, ht, desc`. One row per reading from
//! `setup` with backsight `bs` to `fs`. `ha` is the horizontal reading
//! (angle right, deflection with `R`/`L`, or azimuth, as the import says);
//! `za` the zenith angle (or `va`, a vertical angle); `sd` the slope
//! distance (or `hd`, horizontal); `hi`, `ht` the instrument and target
//! heights; `desc` the point description. A row whose `fs` is its `bs` is
//! the backsight reading: its `ha` is taken off the angles of that setup.
//! Rows follow the traverse: a new setup starts when `setup` (or `bs`)
//! changes. Every other reading at a setup is a sideshot unless it sights
//! the next setup (the course) or the closing point.
//!
//! **Course table** (header `station, angle, distance`, optional `za`,
//! `hi`, `ht`, `desc`): one row per station in traverse order; `angle` is
//! the angle at that station from the previous station (the start's
//! backsight on the first row) to the next, `distance` from it to the
//! next row's station (horizontal, or slope when `za` is given). The last
//! row is the end station; an angle there is the closing angle to the
//! closing reference.
//!
//! Angles in DMS (`87-30-15` or packed `87.3015`), decimal degrees or gon
//! per the unit.

use super::angles::{parse_angle, parse_deflection};
use super::*;

/// What an import read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Import {
    pub setups: Vec<Setup>,
    /// The course table's end station (none for a field book).
    pub end: Option<String>,
    pub warnings: Vec<String>,
    /// `field book` or `course table`.
    pub format: &'static str,
}

fn horiz(text: &str, unit: AngleUnit, kind: HorizKind) -> Option<f64> {
    match kind {
        HorizKind::Deflection => parse_deflection(text, unit),
        _ => parse_angle(text, unit),
    }
}

fn num(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Read a field book or course table CSV (told apart by the header).
///
/// Commas separate the fields, or semicolons (or tabs) when the header row
/// holds no comma: Excel writes those in a decimal-comma locale, so in such
/// a file a decimal comma is read as a point (except in `desc`).
pub fn parse_csv(text: &str, unit: AngleUnit, kind: HorizKind, closing_target: &str) -> Result<Import, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).unwrap_or("");
    let sep = if first.contains(',') { ',' } else if first.contains(';') { ';' } else if first.contains('\t') { '\t' } else { ',' };
    let mut rows = crate::report::parse_csv_with(text, sep);
    if sep != ',' {
        let desc = rows.iter().find(|r| r.iter().any(|f| !f.trim().is_empty()) && !r[0].trim_start().starts_with('#')).and_then(|h| {
            h.iter().position(|f| ["desc", "description"].contains(&f.trim().to_ascii_lowercase().as_str()))
        });
        for r in &mut rows {
            for (i, f) in r.iter_mut().enumerate() {
                if Some(i) != desc {
                    *f = f.replace(',', ".");
                }
            }
        }
    }
    let rows: Vec<Vec<String>> = rows.into_iter().filter(|r| r.iter().any(|f| !f.trim().is_empty())).filter(|r| !r[0].trim_start().starts_with('#')).collect();
    let header: Vec<String> = rows.first().ok_or("The file is empty")?.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    if col(&["setup", "occupied", "at"]).is_some() && col(&["fs", "foresight", "target"]).is_some() {
        return field_book(&header, &rows[1..], unit, kind);
    }
    if col(&["station", "sta", "point"]).is_some() && col(&["angle", "ha"]).is_some() {
        let cols = |names: &[&str]| col(names);
        let st = cols(&["station", "sta", "point"]).expect("checked");
        let get = |r: &Vec<String>, c: Option<usize>| c.and_then(|c| r.get(c)).map(|s| s.trim().to_owned()).unwrap_or_default();
        let (ang, dist, za, hi, ht, desc) = (cols(&["angle", "ha"]), cols(&["distance", "dist", "hd", "sd"]), cols(&["za", "zenith"]), cols(&["hi"]), cols(&["ht"]), cols(&["desc", "description"]));
        let table: Vec<[String; 7]> = rows[1..].iter().map(|r| [get(r, Some(st)), get(r, ang), get(r, dist), get(r, za), get(r, hi), get(r, ht), get(r, desc)]).collect();
        return courses(&table, unit, kind, closing_target);
    }
    Err("The header names neither a field book (setup, bs, fs, ha, za, sd, hi, ht, desc) nor a course table (station, angle, distance)".into())
}

fn field_book(header: &[String], rows: &[Vec<String>], unit: AngleUnit, kind: HorizKind) -> Result<Import, String> {
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let c_setup = col(&["setup", "occupied", "at"]).expect("checked");
    let c_fs = col(&["fs", "foresight", "target"]).expect("checked");
    let (c_bs, c_ha, c_za, c_va, c_sd, c_hd, c_hi, c_ht, c_desc) =
        (col(&["bs", "backsight"]), col(&["ha", "hz", "angle"]), col(&["za", "zenith"]), col(&["va", "vertical"]), col(&["sd", "slope"]), col(&["hd", "horizontal"]), col(&["hi"]), col(&["ht"]), col(&["desc", "description", "code"]));
    if c_ha.is_none() {
        return Err("The field book has no 'ha' column".into());
    }
    let mut out = Import { format: "field book", ..Default::default() };
    for (k, r) in rows.iter().enumerate() {
        let line = k + 2;
        let get = |c: Option<usize>| c.and_then(|c| r.get(c)).map(|s| s.trim().to_owned()).unwrap_or_default();
        let (setup, bs, fs) = (get(Some(c_setup)), get(c_bs), get(Some(c_fs)));
        if setup.is_empty() || fs.is_empty() {
            out.warnings.push(format!("line {line}: no setup or foresight, skipped"));
            continue;
        }
        let hi = num(&get(c_hi)).unwrap_or(0.0);
        let new_setup = match out.setups.last() {
            Some(s) => !s.station.eq_ignore_ascii_case(&setup) || (!bs.is_empty() && !s.backsight.eq_ignore_ascii_case(&bs)),
            None => true,
        };
        if new_setup {
            out.setups.push(Setup { station: setup.clone(), backsight: bs.clone(), bs_reading: 0.0, hi, observations: Vec::new() });
        }
        let s = out.setups.last_mut().expect("pushed");
        if hi != 0.0 {
            s.hi = hi;
        }
        let ha_text = get(c_ha);
        if !bs.is_empty() && fs.eq_ignore_ascii_case(&bs) {
            // The backsight reading.
            if kind == HorizKind::AngleRight && !ha_text.is_empty() {
                s.bs_reading = parse_angle(&ha_text, unit).ok_or_else(|| format!("line {line}: HA '{ha_text}' is not an angle"))?;
            }
            continue;
        }
        let Some(h) = horiz(&ha_text, unit, kind) else {
            out.warnings.push(format!("line {line}: HA '{ha_text}' is not an angle, skipped"));
            continue;
        };
        let mut o = Observation::new(&fs, h, kind);
        let (za, va) = (get(c_za), get(c_va));
        if !za.is_empty() {
            o.vert = Some(parse_angle(&za, unit).ok_or_else(|| format!("line {line}: ZA '{za}' is not an angle"))?);
        } else if !va.is_empty() {
            o.vert = Some(parse_angle(&va, unit).ok_or_else(|| format!("line {line}: VA '{va}' is not an angle"))?);
            o.vert_kind = VertKind::Vertical;
        }
        let (sd, hd) = (get(c_sd), get(c_hd));
        let d = if !sd.is_empty() {
            Some((sd, DistKind::Slope))
        } else if !hd.is_empty() {
            Some((hd, DistKind::Horizontal))
        } else {
            None
        };
        if let Some((d, dk)) = d {
            let v = num(&d).filter(|v| *v >= 0.0).ok_or_else(|| format!("line {line}: distance '{d}' is not a distance"))?;
            o.dist = Some(v);
            o.dist_kind = dk;
        }
        o.ht = num(&get(c_ht)).unwrap_or(0.0);
        o.desc = get(c_desc);
        s.observations.push(o);
    }
    if out.setups.is_empty() {
        return Err("The field book has no readings".into());
    }
    Ok(out)
}

/// Course table rows `[station, angle, distance, za, hi, ht, desc]` to
/// setups (see the module notes). `closing_target` names the closing
/// angle's target.
pub fn courses(rows: &[[String; 7]], unit: AngleUnit, kind: HorizKind, closing_target: &str) -> Result<Import, String> {
    let rows: Vec<&[String; 7]> = rows.iter().filter(|r| !r[0].is_empty()).collect();
    if rows.len() < 2 {
        return Err("A course table needs two stations at least".into());
    }
    let mut out = Import { format: "course table", ..Default::default() };
    let last = rows.len() - 1;
    for (i, r) in rows.iter().enumerate() {
        let line = i + 1;
        let angle = if r[1].is_empty() {
            None
        } else {
            Some(horiz(&r[1], unit, kind).ok_or_else(|| format!("row {line} ({}): angle '{}' is not an angle", r[0], r[1]))?)
        };
        // A loop (the end row is the start again): the start's "previous
        // station" is the one before the end, so the loop's own angular
        // check applies (hunt: a course-table loop with every angle said
        // "no closing azimuth").
        let bs = if i > 0 {
            rows[i - 1][0].clone()
        } else if last >= 2 && rows[last][0].eq_ignore_ascii_case(&r[0]) {
            rows[last - 1][0].clone()
        } else {
            String::new()
        };
        let hi = num(&r[4]).unwrap_or(0.0);
        if i == last {
            out.end = Some(r[0].clone());
            if let Some(a) = angle {
                let mut o = Observation::new(closing_target, a, kind);
                o.desc = r[6].clone();
                out.setups.push(Setup { station: r[0].clone(), backsight: bs, bs_reading: 0.0, hi, observations: vec![o] });
            }
            if !r[2].is_empty() {
                out.warnings.push(format!("row {line} ({}): the end station's distance is not used", r[0]));
            }
            break;
        }
        let a = angle.ok_or_else(|| format!("row {line} ({}): no angle", r[0]))?;
        let d = num(&r[2]).filter(|d| *d > 0.0).ok_or_else(|| format!("row {line} ({}): distance '{}' is not a distance", r[0], r[2]))?;
        let mut o = Observation::new(&rows[i + 1][0], a, kind);
        o.dist = Some(d);
        o.dist_kind = DistKind::Horizontal;
        if !r[3].is_empty() {
            o.vert = Some(parse_angle(&r[3], unit).ok_or_else(|| format!("row {line} ({}): zenith '{}' is not an angle", r[0], r[3]))?);
            o.dist_kind = DistKind::Slope;
        }
        o.ht = num(&r[5]).unwrap_or(0.0);
        o.desc = r[6].clone();
        out.setups.push(Setup { station: r[0].clone(), backsight: bs, bs_reading: 0.0, hi, observations: vec![o] });
    }
    Ok(out)
}

/// The typed `COURSES=` list: `station,angle,distance[,za]` items split by
/// `;` (the last item the end station, with or without a closing angle).
pub fn parse_courses(text: &str, unit: AngleUnit, kind: HorizKind, closing_target: &str) -> Result<Import, String> {
    let rows: Vec<[String; 7]> = text
        .split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|item| {
            let f: Vec<String> = item.split(',').map(|x| x.trim().to_owned()).collect();
            let g = |i: usize| f.get(i).cloned().unwrap_or_default();
            [g(0), g(1), g(2), g(3), String::new(), String::new(), String::new()]
        })
        .collect();
    courses(&rows, unit, kind, closing_target)
}
