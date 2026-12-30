// SPDX-License-Identifier: LGPL-2.1-or-later
//! PI table as CSV, for editing an alignment in a spreadsheet:
//!
//! ```text
//! PI,Station,Northing,Easting,Radius,SpiralIn,SpiralOut,Radius2,SpiralIn2,SpiralOut2,Turn1
//! 1,0+000.000,5000.000000,2000.000000,,,,,,,
//! 2,0+192.611,5166.964542,2096.397023,200.000000,60.000000,60.000000,,,,
//! 3,0+400.000,5200.000000,2300.000000,,,250.000000,,,15.000000
//! ```
//! An empty (or 0) radius is an angle point, and an empty (or 0) spiral
//! length no spiral. Rows can be added, removed or reordered; the PI and
//! Station columns are only for reading (stations are recomputed when the
//! table is applied). Columns are found by their header; without one, the
//! first 7 fields are PI, Station, Northing, Easting, Radius, SpiralIn,
//! SpiralOut (and 11 fields have the same followed by Radius2, SpiralIn2,
//! SpiralOut2, Turn1), 5 or 6 drop the spirals, and fewer also drop the
//! station. Comma, semicolon or tab separated; with semicolons or tabs a
//! decimal comma is accepted.
//!
//! `Radius2` gives the row a **second curve at the same PI**, meeting the
//! first with no tangent between them: compound when it turns the same way,
//! reverse when the other way. `Turn1` (degrees, positive clockwise) says how
//! far the first curve turns, and the second turns the rest; it is needed
//! whenever `Radius2` is set. `SpiralIn`/`SpiralOut` belong to the first
//! curve and `SpiralIn2`/`SpiralOut2` to the second, so the spirals at the
//! joint are `SpiralOut` and `SpiralIn2`.

use std::path::Path;

use crate::alignment::build::{self, Pi};
use crate::alignment::{Alignment, AlignmentData};
use crate::format::format_station;
use crate::project::Project;
use crate::Point;

/// Column indices of Northing, Easting, Radius and the spiral lengths.
#[derive(Clone, Copy)]
struct Columns {
    n: usize,
    e: usize,
    r: usize,
    spiral_in: Option<usize>,
    spiral_out: Option<usize>,
    radius2: Option<usize>,
    spiral_in2: Option<usize>,
    spiral_out2: Option<usize>,
    turn1: Option<usize>,
}

impl Columns {
    /// From a header row, if it names Northing and Easting.
    fn from_header(fields: &[String]) -> Option<Self> {
        let find = |names: &[&str]| fields.iter().position(|f| names.iter().any(|n| f.eq_ignore_ascii_case(n)));
        let n = find(&["Northing", "North", "N", "Y"])?;
        let e = find(&["Easting", "East", "E", "X"])?;
        let r = find(&["Radius", "R"]).unwrap_or(e.max(n) + 1);
        let spiral_in = find(&["SpiralIn", "Spiral In", "Ls1", "LsIn"]);
        let spiral_out = find(&["SpiralOut", "Spiral Out", "Ls2", "LsOut"]);
        let radius2 = find(&["Radius2", "R2"]);
        let spiral_in2 = find(&["SpiralIn2", "Spiral In 2", "Ls1b", "LsIn2"]);
        let spiral_out2 = find(&["SpiralOut2", "Spiral Out 2", "Ls2b", "LsOut2"]);
        let turn1 = find(&["Turn1", "Delta1"]);
        Some(Self { n, e, r, spiral_in, spiral_out, radius2, spiral_in2, spiral_out2, turn1 })
    }

    fn by_count(count: usize) -> Self {
        match count {
            11.. => Self {
                n: 2,
                e: 3,
                r: 4,
                spiral_in: Some(5),
                spiral_out: Some(6),
                radius2: Some(7),
                spiral_in2: Some(8),
                spiral_out2: Some(9),
                turn1: Some(10),
            },
            7.. => Self { n: 2, e: 3, r: 4, spiral_in: Some(5), spiral_out: Some(6), radius2: None, spiral_in2: None, spiral_out2: None, turn1: None },
            5 | 6 => Self { n: 2, e: 3, r: 4, spiral_in: None, spiral_out: None, radius2: None, spiral_in2: None, spiral_out2: None, turn1: None },
            _ => Self { n: 1, e: 2, r: 3, spiral_in: None, spiral_out: None, radius2: None, spiral_in2: None, spiral_out2: None, turn1: None },
        }
    }
}

/// Six decimals, without a "-0.000000".
pub fn fmt(v: f64) -> String {
    format!("{:.6}", (v * 1e6).round() / 1e6 + 0.0)
}

/// Column headers of the table, in the CSV and in the RD_ALIGNEDIT dialog.
pub const HEADERS: [&str; 11] = [
    "PI", "Station", "Northing", "Easting", "Radius", "SpiralIn", "SpiralOut", "Radius2", "SpiralIn2", "SpiralOut2", "Turn1",
];

/// The cells of each row, as written: PI number, station (empty when not
/// known), northing, easting, radius and spiral lengths (empty for none), and
/// the second curve's radius, spirals and the first curve's turn (empty when
/// the PI has one curve). `Turn1` is in degrees.
pub fn rows(pis: &[(Pi, Option<f64>)]) -> Vec<Vec<String>> {
    let len = |v: f64| if v > 0.0 { fmt(v) } else { String::new() };
    pis.iter()
        .enumerate()
        .map(|(i, (p, sta))| {
            let r = p.radius.map(fmt).unwrap_or_default();
            let (si, so) = if p.radius.is_some() { (len(p.spiral_in), len(p.spiral_out)) } else { Default::default() };
            let (r2, si2, so2, turn) = if p.radius2.is_some() {
                (p.radius2.map(fmt).unwrap_or_default(), len(p.spiral_in2), len(p.spiral_out2), fmt(p.turn1.to_degrees()))
            } else {
                Default::default()
            };
            let sta = sta.map(|s| format_station(s, 3)).unwrap_or_default();
            vec![(i + 1).to_string(), sta, fmt(p.point.n), fmt(p.point.e), r, si, so, r2, si2, so2, turn]
        })
        .collect()
}

/// Write PIs with their displayed stations.
pub fn write(path: &Path, pis: &[(Pi, f64)]) -> Result<(), String> {
    let with_sta: Vec<_> = pis.iter().map(|(p, s)| (*p, Some(*s))).collect();
    let mut s = HEADERS.join(",") + "\n";
    for row in rows(&with_sta) {
        s += &(row.join(",") + "\n");
    }
    let s = crate::finite::csv(s, &path.display().to_string())?;
    crate::project::write_atomic(path, s)
}

/// Whether a dialog row has nothing but its PI number and station (a row
/// just added, or one cleared): it is left out.
pub fn is_blank(row: &[String]) -> bool {
    row.iter().skip(2).all(|c| c.trim().is_empty())
}

/// PIs from the cells of the RD_ALIGNEDIT dialog, in the order of
/// [`HEADERS`]. PI and Station are only for reading; blank rows are left
/// out. A decimal comma is accepted. Errors name the PI by its place among
/// the rows kept, which is the number the table shows once renumbered.
pub fn from_rows(rows: &[Vec<String>]) -> Result<Vec<Pi>, String> {
    let c = Columns::by_count(HEADERS.len());
    let mut pis = Vec::new();
    for row in rows.iter().filter(|r| !is_blank(r)) {
        let fields: Vec<String> = row.iter().map(|f| f.trim().replace(',', ".")).collect();
        let at = format!("PI {}", pis.len() + 1);
        let coord = |k: usize, what: &str| -> Result<f64, String> {
            match fields.get(k).map(String::as_str) {
                None | Some("") => Err(format!("{at}: the {what} is empty")),
                Some(v) => v.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or(format!("{at}: {what} '{v}' is not a number")),
            }
        };
        let (n, e) = (coord(c.n, "northing")?, coord(c.e, "easting")?);
        pis.push(curve_values(&fields, c, &at, Point::new(n, e))?);
    }
    if pis.len() < 2 {
        return Err("The table needs at least 2 PIs".into());
    }
    Ok(pis)
}

/// The PI at `point` with the radius, spiral lengths and optional second
/// curve of `fields`.
fn curve_values(fields: &[String], c: Columns, at: &str, point: Point) -> Result<Pi, String> {
    let radius = radius_cell(fields, c.r, at, "radius")?;
    let length = |col: Option<usize>, what: &str| -> Result<f64, String> {
        match col.and_then(|k| fields.get(k)).map(String::as_str) {
            None | Some("") => Ok(0.0),
            Some(v) => match v.parse::<f64>() {
                Ok(v) if v >= 0.0 && v.is_finite() => Ok(v),
                _ => Err(format!("{at}: {what} '{v}' is not a length")),
            },
        }
    };
    let spiral_in = length(c.spiral_in, "spiral in")?;
    let spiral_out = length(c.spiral_out, "spiral out")?;
    let radius2 = match c.radius2 {
        Some(col) => radius_cell(fields, col, at, "second radius")?,
        None => None,
    };
    let spiral_in2 = length(c.spiral_in2, "second spiral in")?;
    let spiral_out2 = length(c.spiral_out2, "second spiral out")?;
    let turn_cell = c.turn1.and_then(|k| fields.get(k)).map(String::as_str).unwrap_or_default();
    let turn1 = match (radius2, turn_cell) {
        (Some(_), "") => return Err(format!("{at}: Turn1 is needed when Radius2 is set")),
        (Some(_), v) => match v.parse::<f64>() {
            Ok(t) if t.is_finite() => t.to_radians(),
            _ => return Err(format!("{at}: Turn1 '{v}' is not an angle")),
        },
        (None, "") => 0.0,
        (None, _) => return Err(format!("{at}: Turn1 needs Radius2")),
    };
    if radius2.is_none() && (spiral_in2 > 0.0 || spiral_out2 > 0.0) {
        return Err(format!("{at}: a second spiral needs Radius2"));
    }
    Ok(Pi { spiral_in, spiral_out, radius2, spiral_in2, spiral_out2, turn1, ..Pi::new(point, radius) })
}

/// A radius cell: empty or 0 is no curve, a negative or bad value an error.
fn radius_cell(fields: &[String], col: usize, at: &str, what: &str) -> Result<Option<f64>, String> {
    match fields.get(col).map(String::as_str) {
        None | Some("") => Ok(None),
        Some(r) => match r.parse::<f64>() {
            Ok(r) if r < 0.0 => Err(format!("{at}: negative {what}")),
            Ok(0.0) => Ok(None),
            Ok(r) if r.is_finite() => Ok(Some(r)),
            _ => Err(format!("{at}: {what} '{r}' is not a number")),
        },
    }
}

pub fn read(path: &Path) -> Result<Vec<Pi>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    parse(&text)
}

fn parse(text: &str) -> Result<Vec<Pi>, String> {
    let mut pis = Vec::new();
    let mut cols: Option<Columns> = None;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let decimal_comma = line.contains(';') || line.contains('\t');
        let fields: Vec<String> = line
            .split([';', '\t'])
            .flat_map(|f| if decimal_comma { vec![f] } else { f.split(',').collect() })
            .map(|f| {
                let f = f.trim().trim_matches('"');
                if decimal_comma { f.replace(',', ".") } else { f.to_owned() }
            })
            .collect();
        if pis.is_empty() && cols.is_none() {
            if let Some(c) = Columns::from_header(&fields) {
                cols = Some(c);
                continue;
            }
        }
        let c = cols.unwrap_or_else(|| Columns::by_count(fields.len()));
        // `NaN` and `inf` parse as f64 but are not coordinates.
        let num = |k: usize| fields.get(k).and_then(|f| f.parse::<f64>().ok()).filter(|v| v.is_finite());
        let (Some(n), Some(e)) = (num(c.n), num(c.e)) else {
            if pis.is_empty() {
                continue; // unrecognised header
            }
            return Err(format!("Line {}: expected PI, Station, Northing, Easting, Radius: '{line}'", i + 1));
        };
        pis.push(curve_values(&fields, c, &format!("Line {}", i + 1), Point::new(n, e))?);
    }
    if pis.len() < 2 {
        return Err("The table needs at least 2 PIs".into());
    }
    Ok(pis)
}

/// Whether the stored `table` is `a`'s own PI table: in the form written now
/// (a pair of curves on one row), or in the older form that wrote the pair as
/// two rows. `None` when the alignment has no PI table form, so no stored
/// table can have been edited.
///
/// Compare the written rows, not the rebuilt geometry: the CSV keeps six
/// decimals, so a table read back from it rebuilds a few microns away and a
/// geometry comparison would call an unchanged table edited.
pub fn unchanged(a: &crate::alignment::Alignment, table: &[Pi]) -> Option<bool> {
    if same(table, &crate::alignment::build::to_pi_table(a).ok()?) {
        return Some(true);
    }
    Some(same(table, &crate::alignment::build::to_pis(a).ok()?))
}

/// Same PIs, to the precision the table is written with.
pub fn same(a: &[Pi], b: &[Pi]) -> bool {
    const TOL: f64 = 2e-6;
    /// The written `Turn1` is in degrees, to six decimals.
    const ANGLE_TOL: f64 = 2e-6 * std::f64::consts::PI / 180.0;
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.point.distance(y.point) <= TOL
                && match (x.radius, y.radius) {
                    (Some(r1), Some(r2)) => {
                        (r1 - r2).abs() <= TOL
                            && (x.spiral_in - y.spiral_in).abs() <= TOL
                            && (x.spiral_out - y.spiral_out).abs() <= TOL
                    }
                    (None, None) => true,
                    _ => false,
                }
                && match (x.radius2, y.radius2) {
                    (Some(r1), Some(r2)) => {
                        (r1 - r2).abs() <= TOL
                            && (x.spiral_in2 - y.spiral_in2).abs() <= TOL
                            && (x.spiral_out2 - y.spiral_out2).abs() <= TOL
                            && (x.turn1 - y.turn1).abs() <= ANGLE_TOL
                    }
                    (None, None) => true,
                    _ => false,
                }
        })
}

/// The state of alignment `name`'s stored PI table as it is now, before a
/// rebuild replaces the alignment it may be compared with: `Some(true)` when
/// the table is the alignment's own derived copy, so rewriting it loses
/// nothing; `Some(false)` when a table exists but is not (it has changes not
/// applied yet, or cannot be read or compared: leave it alone); `None` when
/// the alignment has no table.
pub fn state(p: &Project, name: &str) -> Option<bool> {
    let path = p.pi_table_path(name);
    if !path.exists() {
        return None;
    }
    let own = read(&path).ok().and_then(|table| {
        let data = p.alignment_stored(name).ok()?;
        let a = Alignment::new(&data).ok()?;
        unchanged(&a, &table)
    });
    // A table that cannot be read or compared may still hold the user's
    // edits: it is never overwritten.
    Some(own == Some(true))
}

/// Rewrite alignment `name`'s existing PI table from `data`: the table is
/// the alignment's own derived copy (the caller checked [`state`] before the
/// alignment changed). Returns whether there was a table to write; an
/// alignment with no table gains none.
pub fn rewrite(p: &Project, name: &str, data: &AlignmentData) -> Result<bool, String> {
    let path = p.pi_table_path(name);
    if !path.exists() {
        return Ok(false);
    }
    let a = Alignment::new(data).map_err(|e| e.to_string())?;
    let table = build::to_pi_table_with_stations(&a).map_err(|e| e.to_string())?;
    write(&path, &table)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_formats() {
        let pis = vec![
            Pi::new(Point::new(5000.0, 2000.0), None),
            Pi::new(Point::new(5100.25, 2050.5), Some(150.0)),
            Pi::new(Point::new(5200.0, 2300.0), None),
        ];
        let spiralled = {
            let mut v = pis.clone();
            v[1].spiral_in = 30.0;
            v[1].spiral_out = 45.5;
            v
        };
        let dir = crate::test_support::TempDir::new("pitable");
        let path = dir.join("t.csv");
        let with_sta: Vec<(Pi, f64)> = spiralled.iter().zip([0.0, 112.5, 400.0]).map(|(p, s)| (*p, s)).collect();
        write(&path, &with_sta).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("PI,Station,Northing,Easting,Radius,SpiralIn,SpiralOut,Radius2,SpiralIn2,SpiralOut2,Turn1\n1,0+000.000,5000.000000,"), "{text}");
        assert!(text.contains(",150.000000,30.000000,45.500000,,,,\n"), "{text}");
        assert!(same(&read(&path).unwrap(), &spiralled));
        assert!(!same(&read(&path).unwrap(), &pis));
        // No header, 7 fields.
        let bare7 = "1,0+000,5000,2000,,,\n2,0+112.5,5100.25,2050.5,150,30,45.5\n3,0+400,5200,2300,,,\n";
        assert!(same(&parse(bare7).unwrap(), &spiralled));

        // European spreadsheet export: semicolons and decimal commas.
        let eu = "PI;Northing;Easting;Radius\n1;5000,0;2000,0;\n2;5100,25;2050,5;150\n3;5200;2300;0\n";
        assert!(same(&parse(eu).unwrap(), &pis));
        // Tabs, quotes, blank lines, no header.
        let tabs = "\"1\"\t5000\t2000\t\n\n2\t5100.25\t2050.5\t150\n3\t5200\t2300\n";
        assert!(same(&parse(tabs).unwrap(), &pis));

        // The old 4-column table, and columns in another order.
        let old = "PI,Northing,Easting,Radius\n1,5000,2000,\n2,5100.25,2050.5,150\n3,5200,2300,\n";
        assert!(same(&parse(old).unwrap(), &pis));
        let moved = "Radius,Easting,Northing\n,2000,5000\n150,2050.5,5100.25\n,2300,5200\n";
        assert!(same(&parse(moved).unwrap(), &pis));
        // No header, 5 fields with a station.
        let bare = "1,0+000,5000,2000,\n2,0+112.5,5100.25,2050.5,150\n3,0+400,5200,2300,\n";
        assert!(same(&parse(bare).unwrap(), &pis));

        assert_eq!(fmt(-1e-9), "0.000000");
        assert!(parse("PI,N,E,R\n1,0,0,\n2,x,0,\n").is_err());
        assert!(parse("PI,N,E,R\n1,0,0,-5\n2,1,1,\n").is_err());
        assert!(parse("PI,N,E,R\n1,0,0,\n").is_err());
    }

    #[test]
    fn dialog_rows_round_trip_with_the_csv() {
        let mut pis = vec![
            Pi::new(Point::new(5000.0, 2000.0), None),
            Pi::new(Point::new(5100.25, 2050.5), Some(150.0)),
            Pi::new(Point::new(5200.0, 2300.0), None),
        ];
        pis[1].spiral_in = 30.0;
        pis[1].spiral_out = 45.5;
        let with_sta: Vec<(Pi, f64)> = pis.iter().zip([0.0, 112.5, 400.0]).map(|(p, s)| (*p, s)).collect();
        let cells = rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        assert_eq!(cells[1], ["2", "0+112.500", "5100.250000", "2050.500000", "150.000000", "30.000000", "45.500000", "", "", "", ""]);
        assert_eq!(cells[0][4..], ["", "", "", "", "", "", ""]);
        // Table -> PIs, and the CSV holds the same rows the dialog shows.
        assert!(same(&from_rows(&cells).unwrap(), &pis));
        let dir = crate::test_support::TempDir::new("pitable-rows");
        let path = dir.join("t.csv");
        write(&path, &with_sta).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        assert_eq!(lines[0], HEADERS.join(","));
        assert_eq!(lines[1..], cells.iter().map(|r| r.join(",")).collect::<Vec<_>>()[..]);
        // CSV -> PIs -> table cells again.
        let back = read(&path).unwrap();
        assert!(same(&back, &pis));
        let again = rows(&back.iter().zip(&with_sta).map(|(p, (_, s))| (*p, Some(*s))).collect::<Vec<_>>());
        assert_eq!(again, cells);
        // Unknown stations are left empty.
        assert_eq!(rows(&[(pis[0], None)])[0][1], "");
    }

    #[test]
    fn a_second_curve_round_trips_the_csv() {
        let mut two = Pi::new(Point::new(5000.0, 2000.0), Some(200.0));
        two.radius2 = Some(300.0);
        two.spiral_in = 30.0;
        two.spiral_out = 40.0;
        two.spiral_in2 = 50.0;
        two.spiral_out2 = 60.0;
        two.turn1 = 25.0f64.to_radians();
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), two, Pi::new(Point::new(1000.0, 500.0), None)];
        let with_sta: Vec<(Pi, Option<f64>)> = pis.iter().zip([0.0, 500.0, 1000.0]).map(|(p, s)| (*p, Some(s))).collect();
        let cells = rows(&with_sta);
        assert_eq!(cells[1][4], "200.000000");
        assert_eq!(cells[1][7], "300.000000");
        assert_eq!(cells[1][8], "50.000000");
        assert_eq!(cells[1][9], "60.000000");
        assert_eq!(cells[1][10], "25.000000");
        assert_eq!(cells[0][7..], ["", "", "", ""], "no second curve");
        assert!(same(&from_rows(&cells).unwrap(), &pis));
        // Headerless 11-field rows read the same.
        let bare = "1,0+000,0,0,,,,,,,\n2,0+500,5000,2000,200,30,40,300,50,60,25\n3,0+900,1000,500,,,,,,,\n";
        assert!(same(&parse(bare).unwrap(), &pis));
        // Named columns, in any order; absent ones read as none.
        let named = "Northing,Easting,Radius,Radius2,Turn1\n0,0,,\n5000,2000,200,300,25\n1000,500,,\n";
        let read = parse(named).unwrap();
        assert_eq!(read[1].radius2, Some(300.0));
        assert!((read[1].turn1 - 25.0f64.to_radians()).abs() < 1e-12);
        assert_eq!((read[1].spiral_in, read[1].spiral_in2), (0.0, 0.0));
        // A second curve needs its turn, and neither belongs on a PI without
        // a second radius.
        let no_turn = "Northing,Easting,Radius,Radius2\n0,0,,\n5000,2000,200,300\n1000,500,,\n";
        assert_eq!(parse(no_turn).unwrap_err(), "Line 3: Turn1 is needed when Radius2 is set");
        let lone_turn = "Northing,Easting,Radius,Turn1\n0,0,,\n5000,2000,200,25\n1000,500,,\n";
        assert_eq!(parse(lone_turn).unwrap_err(), "Line 3: Turn1 needs Radius2");
        let lone_spiral = "Northing,Easting,Radius,SpiralIn2\n0,0,,\n5000,2000,200,50\n1000,500,,\n";
        assert_eq!(parse(lone_spiral).unwrap_err(), "Line 3: a second spiral needs Radius2");
        let negative = "Northing,Easting,Radius,Radius2,Turn1\n0,0,,\n5000,2000,200,-300,25\n1000,500,,\n";
        assert_eq!(parse(negative).unwrap_err(), "Line 3: negative second radius");
    }

    #[test]
    fn dialog_rows_are_checked_by_pi() {
        let cell = |r: &[&str]| r.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        // Station and PI number are ignored, blank rows dropped, decimal comma read.
        let ok = vec![
            cell(&["9", "junk", "5000", "2000", "", "", ""]),
            cell(&["", "", " ", "", "", "", ""]),
            cell(&["1", "", "5100,25", "2050.5", "150", "", ""]),
            cell(&["", "", "5200", "2300"]),
        ];
        let pis = from_rows(&ok).unwrap();
        assert_eq!(pis.len(), 3);
        assert_eq!(pis[1].point, Point::new(5100.25, 2050.5));
        assert_eq!(pis[1].radius, Some(150.0));
        assert_eq!(pis[2].radius, None);
        // Errors name the PI as numbered among the rows kept.
        let mut bad = ok.clone();
        bad[2][3] = "x".into();
        assert_eq!(from_rows(&bad).unwrap_err(), "PI 2: easting 'x' is not a number");
        let mut bad = ok.clone();
        bad[3][2] = String::new();
        assert_eq!(from_rows(&bad).unwrap_err(), "PI 3: the northing is empty");
        let mut bad = ok.clone();
        bad[2][4] = "-5".into();
        assert_eq!(from_rows(&bad).unwrap_err(), "PI 2: negative radius");
        let mut bad = ok.clone();
        bad[2][5] = "long".into();
        assert_eq!(from_rows(&bad).unwrap_err(), "PI 2: spiral in 'long' is not a length");
        assert!(from_rows(&ok[..2]).unwrap_err().contains("at least 2"));
        assert!(is_blank(&cell(&["4", "0+100.000", "", "", "", "", ""])));
        assert!(!is_blank(&cell(&["4", "", "", "", "", "", "30"])));
    }
}
