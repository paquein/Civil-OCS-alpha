//! PVI table as CSV, written by the RD_PROFEDIT dialog and applied by
//! RD_PROFAPPLY (like the PI table, `pitable.rs`):
//!
//! ```text
//! PVI,Station,Elevation,GradeIn,GradeOut,Curve,Length,K,LengthIn,LengthOut,Radius
//! 1,0.000,100.000,,1.500,,,,,,
//! 2,200.000,103.000,1.500,-2.000,Parabola,80.000,,,,
//! ```
//! Stations are internal (continuous) stations. Curve is empty (an angle
//! point), Parabola (Length or K), Unsymmetric (LengthIn and LengthOut) or
//! Circular (Length or Radius); a Length or K without a Curve means a
//! parabola. Only the value that defines each curve is filled in (the K of
//! every curve is in `RD_PROFREPORT`). PVI and grades (%) are only for
//! reading. Comma, semicolon or tab separated; with semicolons or tabs
//! a decimal comma is accepted.

use std::path::Path;

use civil_engine::profile::{pvi_report, Pvi, VCurve};

fn fmt(v: f64, d: usize) -> String {
    let p = 10f64.powi(d as i32);
    format!("{:.*}", d, (v * p).round() / p + 0.0)
}

/// Column headers of the table, in the CSV and in the RD_PROFEDIT dialog.
pub const HEADERS: [&str; 11] = ["PVI", "Station", "Elevation", "GradeIn", "GradeOut", "Curve", "Length", "K", "LengthIn", "LengthOut", "Radius"];

/// The cells of each row, as written. The grades need PVIs that form a
/// profile, so a table that does not gets [`rows_lossy`] instead.
pub fn rows(pvis: &[Pvi]) -> Result<Vec<Vec<String>>, String> {
    let report = pvi_report(pvis).map_err(|e| e.to_string())?;
    Ok(cells(pvis, Some(&report)))
}

/// [`rows`] for a table read back: the rows are shown even when their
/// stations do not form a profile yet (a row being fixed in the dialog),
/// with the read-only grades left empty.
pub fn rows_lossy(pvis: &[Pvi]) -> Vec<Vec<String>> {
    cells(pvis, pvi_report(pvis).ok().as_deref())
}

fn cells(pvis: &[Pvi], report: Option<&[civil_engine::profile::PviRow]>) -> Vec<Vec<String>> {
    pvis.iter()
        .enumerate()
        .map(|(i, p)| {
            let r = report.and_then(|r| r.get(i));
            let g = |g: Option<f64>| g.map(|g| fmt(g * 100.0, 3)).unwrap_or_default();
            let o = |v: Option<f64>| v.map(|v| fmt(v, 3)).unwrap_or_default();
            let (curve, length, kk, lin, lout, rad) = match p.curve {
                None => ("", String::new(), String::new(), String::new(), String::new(), String::new()),
                Some(VCurve::Parabola { length: Some(l), .. }) => ("Parabola", fmt(l, 3), String::new(), String::new(), String::new(), String::new()),
                Some(VCurve::Parabola { k: kv, .. }) => ("Parabola", String::new(), o(kv), String::new(), String::new(), String::new()),
                Some(VCurve::Unsymmetric { length_in, length_out }) => ("Unsymmetric", String::new(), String::new(), fmt(length_in, 3), fmt(length_out, 3), String::new()),
                Some(VCurve::Circular { length, radius }) => ("Circular", o(length), String::new(), String::new(), String::new(), o(radius)),
            };
            vec![
                (i + 1).to_string(),
                fmt(p.station, 3),
                fmt(p.elevation, 3),
                g(r.and_then(|r| r.grade_in)),
                g(r.and_then(|r| r.grade_out)),
                curve.to_owned(),
                length,
                kk,
                lin,
                lout,
                rad,
            ]
        })
        .collect()
}

pub fn write(path: &Path, pvis: &[Pvi]) -> Result<(), String> {
    let mut s = format!("{}\n", HEADERS.join(","));
    for row in rows(pvis)? {
        s += &(row.join(",") + "\n");
    }
    // A table half written (disk full, a killed process) would be applied
    // over the profile on the next RD_PROFAPPLY: replace it whole or not
    // at all.
    let s = civil_engine::finite::csv(s, &path.display().to_string())?;
    civil_engine::project::write_atomic(path, s)
}

/// PVIs from the cells of the RD_PROFEDIT dialog, in the order of
/// [`HEADERS`]. PVI and the grades are only for reading; a row with no
/// station, elevation and curve values is blank and left out. Errors name
/// the PVI by its place among the rows.
pub fn from_rows(rows: &[Vec<String>]) -> Result<Vec<Pvi>, String> {
    let kept: Vec<&Vec<String>> = rows
        .iter()
        .filter(|r| r.iter().skip(1).any(|c| !c.trim().is_empty()))
        .collect();
    let mut text = format!("{}\n", HEADERS.join(","));
    for row in &kept {
        let cells: Vec<String> = (0..HEADERS.len()).map(|k| row.get(k).map(|c| c.trim().to_owned()).unwrap_or_default()).collect();
        text += &(cells.join(",") + "\n");
    }
    parse(&text).map_err(|e| {
        // "Line 2" is the first PVI; the dialog numbers rows from 1.
        let Some(rest) = e.strip_prefix("Line ") else { return e };
        let Some((n, tail)) = rest.split_once(": ") else { return e };
        n.parse::<usize>().map(|n| format!("PVI {}: {tail}", n.saturating_sub(1))).unwrap_or(e)
    })
}

/// [`from_rows`]'s counterpart for applying a table: the parsed PVIs with
/// every cell that shows the same value as the current PVI showing the same
/// station, taken from that PVI. Cells display 3 decimals, so a cell parsed
/// back can be off by up to 0.0005 from the value it shows: an untouched
/// cell must keep its exact value, and only a cell whose text changed is an
/// edit. Matching by station (not by row) means deleting or adding a row
/// leaves the other rows' exact values where they were. A row whose station
/// no current PVI shows is new and kept as parsed.
pub fn keep_exact(current: &[Pvi], parsed: Vec<Pvi>) -> Vec<Pvi> {
    let same = |a: f64, b: f64| fmt(a, 3) == fmt(b, 3);
    let same_opt = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) if same(a, b) => Some(b),
        _ => a,
    };
    let same_curve = |a: Option<VCurve>, b: Option<&VCurve>| match (a, b) {
        (Some(VCurve::Parabola { length, k }), Some(VCurve::Parabola { length: b_len, k: b_k })) => {
            Some(VCurve::Parabola { length: same_opt(length, *b_len), k: same_opt(k, *b_k) })
        }
        (Some(VCurve::Unsymmetric { length_in, length_out }), Some(VCurve::Unsymmetric { length_in: b_in, length_out: b_out })) => Some(VCurve::Unsymmetric {
            length_in: if same(length_in, *b_in) { *b_in } else { length_in },
            length_out: if same(length_out, *b_out) { *b_out } else { length_out },
        }),
        (Some(VCurve::Circular { length, radius }), Some(VCurve::Circular { length: b_len, radius: b_rad })) => {
            Some(VCurve::Circular { length: same_opt(length, *b_len), radius: same_opt(radius, *b_rad) })
        }
        (a, _) => a,
    };
    parsed
        .into_iter()
        .map(|p| match current.iter().find(|c| same(p.station, c.station)) {
            Some(c) => Pvi {
                station: c.station,
                elevation: if same(p.elevation, c.elevation) { c.elevation } else { p.elevation },
                curve: same_curve(p.curve, c.curve.as_ref()),
            },
            None => p,
        })
        .collect()
}

pub fn read(path: &Path) -> Result<Vec<Pvi>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    parse(&text)
}

fn parse(text: &str) -> Result<Vec<Pvi>, String> {
    let mut cols: Option<Vec<String>> = None;
    let mut pvis = Vec::new();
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
            if fields.iter().any(|f| f.eq_ignore_ascii_case("Station")) && fields.iter().any(|f| f.eq_ignore_ascii_case("Elevation")) {
                cols = Some(fields.iter().map(|f| f.to_ascii_lowercase()).collect());
                continue;
            }
            return Err("The table needs a header row with Station and Elevation".into());
        };
        let get = |name: &str| c.iter().position(|h| h == name).and_then(|k| fields.get(k)).map(String::as_str).filter(|v| !v.is_empty());
        let num = |name: &str| -> Result<Option<f64>, String> {
            // `NaN` and `inf` parse as f64 but are not table values.
            get(name)
                .map(|v| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("Line {}: {name} '{v}' is not a number", i + 1)))
                .transpose()
        };
        let (Some(station), Some(elevation)) = (num("station")?, num("elevation")?) else {
            return Err(format!("Line {}: needs a Station and an Elevation", i + 1));
        };
        let pos = |name: &str| -> Result<Option<f64>, String> {
            match num(name)? {
                Some(v) if v < 0.0 => Err(format!("Line {}: negative {name}", i + 1)),
                Some(v) if v == 0.0 => Ok(None),
                v => Ok(v),
            }
        };
        let (length, k, lin, lout, radius) = (pos("length")?, pos("k")?, pos("lengthin")?, pos("lengthout")?, pos("radius")?);
        let curve = match get("curve").map(str::to_ascii_lowercase).as_deref() {
            None | Some("") | Some("none") if length.is_none() && k.is_none() => None,
            None | Some("") | Some("none") | Some("parabola") | Some("paracurve") => match (length, k) {
                (None, None) => None,
                (Some(l), None) => Some(VCurve::Parabola { length: Some(l), k: None }),
                (Some(_), Some(_)) => return Err(format!("Line {}: give a parabola a Length or a K, not both", i + 1)),
                (None, Some(k)) => Some(VCurve::Parabola { length: None, k: Some(k) }),
            },
            Some("unsymmetric") | Some("unsymparacurve") => match (lin, lout) {
                (Some(a), Some(b)) => Some(VCurve::Unsymmetric { length_in: a, length_out: b }),
                _ => return Err(format!("Line {}: an unsymmetric curve needs LengthIn and LengthOut", i + 1)),
            },
            Some("circular") | Some("circcurve") => match (radius, length) {
                (Some(r), _) => Some(VCurve::Circular { length: None, radius: Some(r) }),
                (None, Some(l)) => Some(VCurve::Circular { length: Some(l), radius: None }),
                _ => return Err(format!("Line {}: a circular curve needs a Radius or Length", i + 1)),
            },
            Some(other) => return Err(format!("Line {}: unknown curve '{other}' (Parabola, Unsymmetric, Circular)", i + 1)),
        };
        pvis.push(Pvi { station, elevation, curve });
    }
    if pvis.len() < 2 {
        return Err("The table needs at least 2 PVIs".into());
    }
    Ok(pvis)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run `test` in this binary under a 16 KiB file-size limit, as the
    /// engine's write-failure checks do: a write past it fails with EFBIG,
    /// like a write to a full disk.
    fn run_limited(test: &str) -> std::process::Output {
        let exe = std::env::current_exe().expect("the test binary's own path");
        std::process::Command::new("bash")
            .arg("-c")
            .arg("ulimit -f 16; trap '' XFSZ; exec \"$0\" \"$@\"")
            .arg(exe)
            .arg(test)
            .args(["--exact", "--ignored", "--nocapture"])
            .env("CIVIL_WRITE_LIMIT_TEST", "1")
            .output()
            .expect("run the limited child")
    }

    #[test]
    fn a_table_write_under_a_full_disk_keeps_the_old_table() {
        let out = run_limited("proftable::tests::limited_table_write_keeps_the_old_table");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "the limited child failed:\n{text}");
        assert!(text.contains("1 passed"), "the limited child did not run its check:\n{text}");
    }

    /// The dialog's OK writes the table before it applies it: a half table
    /// (disk full, a killed process) would later be applied over the profile
    /// as if it were the dialog's rows, so the old one must survive.
    #[test]
    #[ignore = "run by a_table_write_under_a_full_disk_keeps_the_old_table, with a file-size limit"]
    fn limited_table_write_keeps_the_old_table() {
        if std::env::var_os("CIVIL_WRITE_LIMIT_TEST").is_none() {
            return;
        }
        let dir = civil_engine::test_support::TempDir::new("proftable-limit");
        let path = dir.join("table.csv");
        let old = vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)];
        write(&path, &old).expect("the old table writes");
        let before = std::fs::read(&path).unwrap();
        let big: Vec<Pvi> = (0..2000).map(|i| Pvi::new(f64::from(i) * 10.0, 100.0)).collect();
        let err = write(&path, &big).expect_err("the table past the limit fails");
        assert!(err.contains("Cannot write"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "the old table is still there, whole");
        assert_eq!(read(&path).unwrap(), old, "and it is still the old table");
    }

    #[test]
    fn round_trip() {
        let pvis = vec![
            Pvi::new(0.0, 100.0),
            Pvi { station: 200.0, elevation: 103.0, curve: Some(VCurve::Parabola { length: Some(80.0), k: None }) },
            Pvi { station: 400.0, elevation: 99.0, curve: Some(VCurve::Parabola { length: None, k: Some(25.0) }) },
            Pvi { station: 600.0, elevation: 104.0, curve: Some(VCurve::Unsymmetric { length_in: 40.0, length_out: 60.0 }) },
            Pvi { station: 800.0, elevation: 101.0, curve: Some(VCurve::Circular { length: None, radius: Some(3000.0) }) },
            Pvi::new(1000.0, 102.0),
        ];
        let dir = civil_engine::test_support::TempDir::new("proftable");
        let path = dir.join("t.csv");
        write(&path, &pvis).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("2,200.000,103.000,1.500,-2.000,Parabola,80.000,,,,"), "{text}");
        assert!(text.contains("3,400.000,99.000,-2.000,2.500,Parabola,,25.000,,,"), "{text}");
        assert_eq!(read(&path).unwrap(), pvis);
        // The dialog's cells round-trip; a blank row is left out and a bad
        // row is named by its PVI.
        let cells = rows(&pvis).unwrap();
        assert_eq!(from_rows(&cells).unwrap(), pvis);
        let mut blank = cells.clone();
        blank.push(vec![String::new(); HEADERS.len()]);
        assert_eq!(from_rows(&blank).unwrap(), pvis);
        let mut bad = cells.clone();
        bad[1][2] = "abc".into();
        assert!(from_rows(&bad).unwrap_err().starts_with("PVI 2:"), "{:?}", from_rows(&bad));
        // Semicolons with decimal commas; a bare Length means a parabola.
        let p = parse("Station;Elevation;Length\n0;10,5;\n100;12;50\n200;11;\n").unwrap();
        assert_eq!(p[1].curve, Some(VCurve::Parabola { length: Some(50.0), k: None }));
        assert_eq!(p[0].elevation, 10.5);
        assert!(parse("Station,Elevation,Curve\n0,1,\n10,2,Spline\n20,1,\n").is_err());
        assert!(parse("0,1\n10,2\n").is_err());
    }

    /// Cells show 3 decimals: reading a table back rounds every value, but
    /// an untouched cell must keep the profile's exact value and an edited
    /// one the typed value. A curve keeps its exact parts too.
    #[test]
    fn display_rounding_keeps_the_exact_values() {
        let current = vec![
            Pvi { station: 0.0, elevation: 100.0004, curve: None },
            Pvi { station: 123.4567, elevation: 101.9876, curve: Some(VCurve::Parabola { length: None, k: Some(25.0004) }) },
            Pvi { station: 200.0, elevation: 99.9996, curve: Some(VCurve::Circular { length: None, radius: Some(3000.0007) }) },
        ];
        let shown = rows(&current).unwrap();
        let parsed = from_rows(&shown).unwrap();
        assert_ne!(parsed, current, "the cells alone lose the exact values");
        assert_eq!(keep_exact(&current, parsed), current, "no edit keeps every value exactly");
        // An edited elevation keeps the typed value; the row's other cells
        // stay exact.
        let mut edited = shown.clone();
        edited[1][2] = "102.000".into();
        let kept = keep_exact(&current, from_rows(&edited).unwrap());
        assert_eq!(kept[1].elevation, 102.0);
        assert_eq!(kept[1].station, 123.4567);
        assert_eq!(kept[1].curve, current[1].curve);
        assert_eq!(kept[0].elevation, 100.0004);
        // An edited K keeps its typed value, the station stays exact.
        let mut edited = shown.clone();
        edited[1][7] = "30.000".into();
        let kept = keep_exact(&current, from_rows(&edited).unwrap());
        assert_eq!(kept[1].curve, Some(VCurve::Parabola { length: None, k: Some(30.0) }));
        assert_eq!(kept[1].station, 123.4567);
        // A deleted row does not shift the rest: a row keeps the exact
        // values of the current PVI showing its station, wherever it moved.
        let mut deleted = shown.clone();
        deleted.remove(0);
        let kept = keep_exact(&current, from_rows(&deleted).unwrap());
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].station, 123.4567, "the moved row keeps its exact station");
        assert_eq!(kept[0].elevation, 101.9876);
        assert_eq!(kept[0].curve, current[1].curve);
        assert_eq!((kept[1].station, kept[1].elevation), (200.0, 99.9996), "nor is the row after it rounded");
        assert_eq!(kept[1].curve, current[2].curve);
        // An edited station no longer shows a current PVI's station: the
        // row is kept as typed.
        let mut edited = shown.clone();
        edited[1][1] = "130.000".into();
        let kept = keep_exact(&current, from_rows(&edited).unwrap());
        assert_eq!((kept[1].station, kept[1].elevation), (130.0, 101.988));
        assert_eq!(kept[1].curve, Some(VCurve::Parabola { length: None, k: Some(25.0) }));
        // An added row is new and kept as typed.
        let mut added = shown.clone();
        added.push(vec!["".into(), "250.000".into(), "103.001".into(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new()]);
        let kept = keep_exact(&current, from_rows(&added).unwrap());
        assert_eq!(kept.len(), 4);
        assert_eq!((kept[3].station, kept[3].elevation), (250.0, 103.001));
    }

    /// A table read back with rows that do not form a profile yet (a row
    /// being fixed in the dialog) still shows its rows, with the grades
    /// blank.
    #[test]
    fn a_table_that_does_not_form_a_profile_still_shows_its_rows() {
        let pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(0.0, 101.0)];
        assert!(rows(&pvis).is_err());
        let cells = rows_lossy(&pvis);
        assert_eq!(cells.len(), 2);
        assert_eq!((cells[1][1].as_str(), cells[1][2].as_str()), ("0.000", "101.000"));
        assert_eq!((cells[0][3].as_str(), cells[0][4].as_str()), ("", ""), "the grades need a profile");
    }

    /// A damaged PVI table: `NaN` and `inf` parse as f64 but are not
    /// stations, elevations or curve values; an empty or truncated table is
    /// an error, never a panic.
    #[test]
    fn damaged_tables_are_errors() {
        for text in [
            "",
            "Station,Elevation\n",
            "Station,Elevation\n0,1\n",
            "Station,Elevation\nnan,1\n10,2\n",
            "Station,Elevation\n0,1\n10,inf\n",
            "Station,Elevation\n0,1\n10,1e400\n",
            "Station,Elevation,Length\n0,1,nan\n10,2,\n",
            "Station,Elevation,Length\n0,1,inf\n10,2,\n",
            "Station,Elevation,Radius\n0,1,nan\n10,2,\n",
            "Not a table\n0,1\n10,2\n",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
        assert!(parse("Station,Elevation\n0,1\n10,2").is_ok());
    }
}
