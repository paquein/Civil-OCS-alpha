// SPDX-License-Identifier: GPL-3.0-or-later
//! Superelevation table as CSV, written by the RD_SUPEREDIT dialog and
//! applied by RD_SUPERAPPLY (Civil 3D's Superelevation Tabular Editor),
//! like the PI and PVI tables:
//!
//! ```text
//! Curve,Side,Radius,E,RunoutIn,RunoffIn,RunoutOut,RunoffOut,BeginNormalCrown,…,EndNormalCrown
//! 1,Right,200.000,6.000,14.40,43.20,14.40,43.20,1+033.453,…,1+590.000
//! ```
//! Stations are displayed stations (station equations applied). Curve, Side,
//! Radius, Runout and Runoff are only for reading; the run lengths are
//! computed from the row's own stations, and a direct rotation has a runout
//! of 0 at that end. Rows are matched to curves by Curve. Comma, semicolon or
//! tab separated; with semicolons or tabs a decimal comma is accepted. A
//! table without the run columns (every table written before they existed)
//! reads the same.

use std::path::Path;

use civil_engine::alignment::{Alignment, Side};
use civil_engine::superelevation::CurveSuper;

use crate::draw::format_station;

pub const COLUMNS: [&str; 8] = ["BeginNormalCrown", "LevelCrown", "ReverseCrown", "BeginFullSuper", "EndFullSuper", "ReverseCrownOut", "LevelCrownOut", "EndNormalCrown"];

/// Column headers of the table, in the CSV and in the RD_SUPEREDIT dialog.
/// The four run columns sit after E so they read beside it; the 8 stations
/// follow in their order.
pub const HEADERS: [&str; 16] = [
    "Curve",
    "Side",
    "Radius",
    "E",
    "RunoutIn",
    "RunoffIn",
    "RunoutOut",
    "RunoffOut",
    "BeginNormalCrown",
    "LevelCrown",
    "ReverseCrown",
    "BeginFullSuper",
    "EndFullSuper",
    "ReverseCrownOut",
    "LevelCrownOut",
    "EndNormalCrown",
];

/// One edited row: the curve's number (1-based), its 8 stations (internal), its e (%).
pub type Row = (usize, [f64; 8], f64);

/// A row's runout and runoff at entry and exit, in metres, computed from its
/// own critical stations: runout is the outside lane's turn from normal
/// crown to level crown, runoff the turn from level crown to full Se. A
/// direct rotation (`RDE`/`RDS`) is one ramp from level to full, so its
/// runout is 0. The hand overrides move the stations, so these follow them.
#[cfg(test)]
fn run_lengths(c: &CurveSuper) -> [f64; 4] {
    run_lengths_at(&c.stations(), c.direct_entry, c.direct_exit)
}

/// [`run_lengths`] for a row's stations as shown (a table read back may hold
/// hand edits), with the end shapes of the curve they belong to.
fn run_lengths_at(st: &[f64; 8], direct_entry: bool, direct_exit: bool) -> [f64; 4] {
    let (rout_in, roff_in) = if direct_entry { (0.0, st[3] - st[0]) } else { (st[1] - st[0], st[3] - st[1]) };
    let (rout_out, roff_out) = if direct_exit { (0.0, st[7] - st[4]) } else { (st[7] - st[6], st[6] - st[4]) };
    // A station out of order (only a damaged file) reads as no length.
    [rout_in.max(0.0), roff_in.max(0.0), rout_out.max(0.0), roff_out.max(0.0)]
}

/// The cells of each row, as written: curve number, side, radius, e, the
/// four run lengths and the 8 critical stations (displayed). Side, Radius
/// and the run lengths come from `curves` (the calculated rows); a row
/// naming no curve leaves them empty.
pub fn cells(a: &Alignment, rows: &[Row], curves: &[CurveSuper]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|(n, st, e)| {
            let c = n.checked_sub(1).and_then(|k| curves.get(k));
            let side = c.map(|c| if c.side == Side::Right { "Right" } else { "Left" }).unwrap_or_default();
            let radius = c.map(|c| format!("{:.3}", c.radius)).unwrap_or_default();
            let mut row = vec![n.to_string(), side.to_owned(), radius, format!("{:.3}", e)];
            match c {
                Some(c) => row.extend(run_lengths_at(st, c.direct_entry, c.direct_exit).map(|v| format!("{v:.2}"))),
                None => row.extend(std::iter::repeat_n(String::new(), 4)),
            }
            row.extend(st.iter().map(|x| format_station(a.internal_to_station(*x), 3)));
            row
        })
        .collect()
}

/// The cells of the calculated rows, one per curve.
pub fn rows(a: &Alignment, curves: &[CurveSuper]) -> Vec<Vec<String>> {
    let rows: Vec<Row> = curves.iter().enumerate().map(|(i, c)| (i + 1, c.stations(), c.e_design)).collect();
    cells(a, &rows, curves)
}

pub fn text(a: &Alignment, curves: &[CurveSuper]) -> String {
    let mut s = format!("{}\n", HEADERS.join(","));
    for row in rows(a, curves) {
        s += &(row.join(",") + "\n");
    }
    s
}

fn write_text(path: &Path, text: String) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = civil_engine::finite::csv(text, &path.display().to_string())?;
    civil_engine::project::write_atomic(path, text)
}

/// Rows from the cells of the RD_SUPEREDIT dialog, in the order of
/// [`HEADERS`]: curve number, e, the 4 run lengths and the 8 stations. Side,
/// Radius and the run lengths are only for reading; a row with no e and no
/// station is blank and left out. Errors name the row's place among the
/// dialog's rows.
pub fn from_rows(a: &Alignment, rows: &[Vec<String>]) -> Result<Vec<Row>, String> {
    /// The first station column in [`HEADERS`].
    const STATIONS_AT: usize = 8;
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let cells: Vec<String> = row.iter().map(|c| c.trim().to_owned()).collect();
        let get = |k: usize| cells.get(k).map(String::as_str).unwrap_or("");
        let blank = get(3).is_empty() && COLUMNS.iter().enumerate().all(|(k, _)| get(STATIONS_AT + k).is_empty());
        if blank {
            continue;
        }
        let at = format!("Row {}", i + 1);
        let curve: usize = get(0).parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("{at}: '{}' is not a curve number", get(0)))?;
        let e: f64 = get(3).replace(',', ".").parse().ok().filter(|e: &f64| e.is_finite()).ok_or_else(|| format!("{at}: '{}' is not an e (%)", get(3)))?;
        let mut st = [0.0; 8];
        for (k, name) in COLUMNS.iter().enumerate() {
            let v = get(STATIONS_AT + k);
            st[k] = a.station_to_internal(station(v).ok_or_else(|| format!("{at}: {name} '{v}' is not a station"))?);
        }
        out.push((curve, st, e));
    }
    Ok(out)
}

/// Write edited rows back as the table, one row per curve.
pub fn write_rows(path: &Path, a: &Alignment, rows: &[Row], curves: &[CurveSuper]) -> Result<(), String> {
    let mut s = format!("{}\n", HEADERS.join(","));
    for row in cells(a, rows, curves) {
        s += &(row.join(",") + "\n");
    }
    write_text(path, s)
}

/// Whether `rows` (a table read back) hold the values of `curves` to the
/// table's own precision: nothing in it was edited.
pub fn matches(rows: &[Row], curves: &[CurveSuper]) -> bool {
    rows.len() == curves.len() && rows.iter().zip(curves).all(|((_, st, e), c)| (e - c.e_design).abs() <= 0.001 && st.iter().zip(c.stations()).all(|(x, y)| (x - y).abs() <= 0.001))
}

/// [`from_rows`]'s counterpart for applying a table: the parsed rows with
/// every station and e that shows the same value as the curve of that
/// number, taken from `curves` (the current rows, overrides applied). The
/// cells display 3 decimals, so a cell parsed back can be off by up to
/// 0.0005: an untouched cell must keep its exact value, and only a cell
/// whose text changed is an edit. A row naming no such curve is kept as it
/// is (applying it reports the curve number).
pub fn keep_exact(curves: &[CurveSuper], rows: Vec<Row>) -> Vec<Row> {
    const HALF_CELL: f64 = 0.0005 + 1e-9;
    rows.into_iter()
        .map(|(n, st, e)| {
            let Some(c) = n.checked_sub(1).and_then(|k| curves.get(k)) else { return (n, st, e) };
            let calc = c.stations();
            let mut st = st;
            for (x, y) in st.iter_mut().zip(calc) {
                if (*x - y).abs() <= HALF_CELL {
                    *x = y;
                }
            }
            let e = if (e - c.e_design).abs() <= HALF_CELL { c.e_design } else { e };
            (n, st, e)
        })
        .collect()
}

pub fn write(path: &Path, a: &Alignment, curves: &[CurveSuper]) -> Result<(), String> {
    write_text(path, text(a, curves))
}

pub fn read(path: &Path, a: &Alignment) -> Result<Vec<Row>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    parse(&text, a)
}

fn station(s: &str) -> Option<f64> {
    s.replace('+', "").parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn parse(text: &str, a: &Alignment) -> Result<Vec<Row>, String> {
    let mut cols: Option<Vec<String>> = None;
    let mut rows = Vec::new();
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
        let Some(c) = &cols else {
            let lower: Vec<String> = fields.iter().map(|f| f.to_ascii_lowercase()).collect();
            if lower.iter().any(|f| f == "curve") && lower.iter().any(|f| f == "e") {
                for need in COLUMNS {
                    if !lower.contains(&need.to_ascii_lowercase()) {
                        return Err(format!("The superelevation table has no {need} column"));
                    }
                }
                cols = Some(lower);
            }
            continue;
        };
        let get = |name: &str| c.iter().position(|h| h == &name.to_ascii_lowercase()).and_then(|k| fields.get(k)).map(String::as_str).unwrap_or("");
        let line_no = i + 1;
        let curve: usize = get("curve").parse().map_err(|_| format!("Line {line_no}: '{}' is not a curve number", get("curve")))?;
        let e: f64 = get("e").parse().ok().filter(|e: &f64| e.is_finite()).ok_or_else(|| format!("Line {line_no}: '{}' is not an e (%)", get("e")))?;
        let mut st = [0.0; 8];
        for (k, name) in COLUMNS.iter().enumerate() {
            let v = get(name);
            st[k] = a.station_to_internal(station(v).ok_or_else(|| format!("Line {line_no}: {name} '{v}' is not a station"))?);
        }
        rows.push((curve, st, e));
    }
    if cols.is_none() {
        return Err("The superelevation table has no header row (Curve, E, BeginNormalCrown, …)".into());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::StaEquationData;
    use civil_engine::alignment::AlignmentData;
    use civil_engine::superelevation::{calculate, SuperelevationSettings};
    use civil_engine::Point;

    /// The cells show 3 decimals: reading a table back rounds every value,
    /// but an untouched cell must keep the curve's exact value and an
    /// edited one the typed value.
    #[test]
    fn display_rounding_keeps_the_exact_values() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let mut d = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        d.sta_equations = vec![StaEquationData { sta_back: 1200.0, sta_ahead: 1150.0, sta_internal: None, desc: None }];
        let a = Alignment::new(&d).unwrap();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let shown = cells(&a, &curves.iter().enumerate().map(|(i, c)| (i + 1, c.stations(), c.e_design)).collect::<Vec<_>>(), &curves);
        let parsed = from_rows(&a, &shown).unwrap();
        let kept = keep_exact(&curves, parsed);
        for ((_, st, e), c) in kept.iter().zip(&curves) {
            assert_eq!(*st, c.stations(), "no edit keeps every station exactly");
            assert_eq!(*e, c.e_design, "no edit keeps e exactly");
        }
        // A typed e keeps its value; the row's stations stay exact.
        let mut edited = shown.clone();
        edited[0][3] = "4.500".into();
        let kept = keep_exact(&curves, from_rows(&a, &edited).unwrap());
        assert_eq!(kept[0].2, 4.5);
        assert_eq!(kept[0].1, curves[0].stations());
        // A typed station keeps its value; the other stations and e stay exact.
        // The stations start at cell 8 (after Curve, Side, Radius, E and the
        // four run lengths).
        let at = format_station(a.internal_to_station(curves[0].begin_full_super), 3);
        let moved = format_station(a.internal_to_station(curves[0].begin_full_super) + 1.0, 3);
        let mut edited = shown.clone();
        edited[0][8 + 3] = moved.clone();
        let kept = keep_exact(&curves, from_rows(&a, &edited).unwrap());
        assert!((kept[0].1[3] - a.station_to_internal(station(&moved).unwrap())).abs() < 1e-9);
        assert_ne!(kept[0].1[3], curves[0].stations()[3]);
        assert_eq!(kept[0].1[..3], curves[0].stations()[..3]);
        assert_eq!(kept[0].2, curves[0].e_design);
        assert!(!at.is_empty());
        // The run columns are for reading: typed values change nothing.
        let untouched = keep_exact(&curves, from_rows(&a, &shown).unwrap());
        let mut edited = shown.clone();
        for k in 4..8 {
            edited[0][k] = "999".into();
        }
        assert_eq!(keep_exact(&curves, from_rows(&a, &edited).unwrap()), untouched);
        // A row naming no curve is kept as it is.
        let stray = vec![(9, [1.0; 8], 6.0)];
        assert_eq!(keep_exact(&curves, stray.clone()), stray);
    }

    /// A balanced pair fixed by direct rotation has one ramp from level to
    /// full super at the shared end: runout 0, runoff the whole length there.
    /// The other end keeps the normal crown shape with a runout.
    #[test]
    fn a_direct_rotation_row_has_runout_0() {
        use civil_engine::balance::{balance_and_fix, curve_supers, BalanceCurve, CurveDirection, CurveInfo, PairOutcome};
        let curves = [
            BalanceCurve { dir: CurveDirection::Left, pc: 1300.0, pt: 1500.0, se: 5.0, runoff: 75.0, spiral: false },
            BalanceCurve { dir: CurveDirection::Right, pc: 1560.0, pt: 1800.0, se: 4.0, runoff: 60.0, spiral: false },
        ];
        let bal = balance_and_fix(&curves, &Default::default()).unwrap();
        assert_eq!(bal.pairs[0].outcome, PairOutcome::FixedDirectRotation);
        let info: Vec<CurveInfo> = curves
            .iter()
            .map(|c| CurveInfo { start: c.pc, end: c.pt, radius: 400.0, left: c.dir == CurveDirection::Left })
            .collect();
        let supers = curve_supers(&bal, &info);
        assert!(supers[0].direct_exit && supers[1].direct_entry);
        let first = run_lengths(&supers[0]);
        let second = run_lengths(&supers[1]);
        assert_eq!(first[2], 0.0, "the first curve's exit is a direct rotation");
        assert_eq!(second[0], 0.0, "the second curve's entry is a direct rotation");
        assert!(first[0] > 0.0 && first[1] > 0.0, "its entry keeps a runout and runoff");
        assert!(first[3] > 0.0 && second[1] > 0.0);
        assert!((first[3] - (supers[0].end_normal_crown - supers[0].end_full_super)).abs() < 1e-9);
        assert!((second[1] - (supers[1].begin_full_super - supers[1].begin_normal_crown)).abs() < 1e-9);
    }

    /// A table written before the run columns existed reads the same, and
    /// its rows show the run lengths computed from their own stations.
    #[test]
    fn an_old_table_without_the_run_columns_reads() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        // The new row without its run cells is an old table's row.
        let new = cells(&a, &[(1, curves[0].stations(), curves[0].e_design)], &curves);
        let old_row: Vec<String> = new[0].iter().enumerate().filter(|(k, _)| *k < 4 || *k >= 8).map(|(_, v)| v.clone()).collect();
        let old: Vec<&str> = HEADERS.iter().take(4).chain(HEADERS.iter().skip(8)).copied().collect();
        let t = format!("{}\n{}\n", old.join(","), old_row.join(","));
        let rows = parse(&t, &a).unwrap();
        assert_eq!(rows.len(), 1);
        let shown = cells(&a, &rows, &curves);
        assert_eq!(shown[0].len(), HEADERS.len(), "the old table's row is shown with the run columns");
        let runs = run_lengths(&curves[0]);
        for (k, v) in runs.iter().enumerate() {
            assert_eq!(shown[0][4 + k], format!("{v:.2}"));
        }
    }

    #[test]
    fn round_trip_with_a_station_equation() {
        // R 300 curve; stations jump from 1+200 back to 1+150 (overlapping stations) before it.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let mut d = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        d.sta_equations = vec![StaEquationData { sta_back: 1200.0, sta_ahead: 1150.0, sta_internal: None, desc: None }];
        let a = Alignment::new(&d).unwrap();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let t = text(&a, &curves);
        assert!(t.starts_with("Curve,Side,Radius,E,RunoutIn,RunoffIn,RunoutOut,RunoffOut,BeginNormalCrown,"), "{t}");
        // The run columns hold the lengths from the row's own stations.
        let runs = run_lengths(&curves[0]);
        assert!(t.contains(&format!(",{:.2},{:.2},{:.2},{:.2},", runs[0], runs[1], runs[2], runs[3])), "{t}");
        assert!((runs[0] - (curves[0].level_crown - curves[0].begin_normal_crown)).abs() < 1e-9);
        assert!((runs[1] - (curves[0].begin_full_super - curves[0].level_crown)).abs() < 1e-9);
        let rows = parse(&t, &a).unwrap();
        assert_eq!(rows.len(), curves.len());
        for ((n, st, e), c) in rows.iter().zip(&curves) {
            assert!((*e - c.e_design).abs() < 0.0006);
            for (x, y) in st.iter().zip(c.stations()) {
                assert!((x - y).abs() < 0.0006, "{x} vs {y}");
            }
            assert!(*n >= 1);
        }
        // Displayed stations in the file are after the equation (internal − 50).
        let shown = format_station(a.internal_to_station(curves[0].begin_full_super), 3);
        assert!(t.contains(&shown));
        assert!((a.internal_to_station(curves[0].begin_full_super) - (curves[0].begin_full_super - 50.0)).abs() < 1e-9);
        // Semicolons with decimal commas.
        let semi = t.replace(',', ";").replace('.', ",");
        assert_eq!(parse(&semi, &a).unwrap().len(), rows.len());
        assert!(parse("Curve,E\n1,6\n", &a).unwrap_err().contains("BeginNormalCrown"));
        // The dialog's cells round-trip; a blank row is left out and a bad
        // one is named.
        let cells = crate::supertable::rows(&a, &curves);
        assert_eq!(cells.len(), curves.len());
        assert!(matches(&from_rows(&a, &cells).unwrap(), &curves));
        let mut blank = cells.clone();
        blank.push(vec![String::new(); HEADERS.len()]);
        assert_eq!(from_rows(&a, &blank).unwrap().len(), curves.len());
        assert!(from_rows(&a, &[vec!["x".into(), String::new(), String::new(), "6".into()]]).unwrap_err().contains("Row 1"));
    }
}
