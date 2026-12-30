// SPDX-License-Identifier: GPL-3.0-or-later
//! Cross-check of `balance_and_fix` against a real run of the VB6 app
//! (`chaparral.TBL`, written by SDSKreppi from `chaparral.txt` with `sdrppi.in`).
//!
//! The files are the user's own project data and are NOT in the repo. The test
//! reads them from `Civil Tools/Example Files/extract.zip` with `unzip -p` and
//! is skipped when the zip or `unzip` is missing. Nothing from the files is
//! copied into the repo; the expected values are read from the TBL at run time.
//!
//! TBL row (comma separated): 0 PC, 1 PT, 2 L, 3 R, 4 der/izq, 5 Se, 6 Roff,
//! 7 Rout, 8-10 entry rout/roff/pct, 11-13 exit rout/roff/pct, 14 l, 15 L1,
//! 16 share, 17 begin, 18 finish, 23-24 codes (CI / RDE / RDS).

use civil_engine::balance::*;
use std::process::Command;

fn unzip_member(member: &str) -> Option<String> {
    let zip = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Example Files/extract.zip");
    if !std::path::Path::new(zip).exists() {
        return None;
    }
    let out = Command::new("unzip").args(["-p", zip, member]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).replace('\r', ""))
}

struct Row {
    f: Vec<String>,
}

impl Row {
    fn n(&self, i: usize) -> f64 {
        self.f.get(i).and_then(|s| s.trim().parse().ok()).unwrap_or(f64::NAN)
    }
    fn s(&self, i: usize) -> &str {
        self.f.get(i).map(|s| s.trim()).unwrap_or("")
    }
}

struct Report {
    rows: usize,
    /// Ends the VB left as `Command1`/`Command3` made them: the engine must match.
    plain_ends: usize,
    plain_bad: Vec<String>,
    /// Ends with an RDE/RDS/CI code or a runoff that is not the project's: written by a
    /// pair fix or typed by hand in the grid.
    touched_ends: usize,
    touched_bad: Vec<String>,
}

fn compare() -> Option<Report> {
    let tbl = unzip_member("extract/PROJECT FILES/chaparral.TBL")?;
    let rows: Vec<Row> = tbl
        .lines()
        .skip(2)
        .filter(|l| !l.trim().is_empty())
        .map(|l| Row { f: l.split(',').map(str::to_string).collect() })
        .collect();
    let input: Vec<BalanceCurve> = rows
        .iter()
        .map(|r| BalanceCurve {
            dir: if r.s(4) == "der" { CurveDirection::Right } else { CurveDirection::Left },
            pc: r.n(0),
            pt: r.n(1),
            se: r.n(5),
            runoff: r.n(6),
            spiral: false,
        })
        .collect();
    let s = BalanceSettings::default();
    let plain = balance(&input, &s).expect("balance").curves;
    // The VB's pair fixes use a literal crown of 2.5 while the project box says 2
    // (balance:1546, 1573); the engine uses one crown. Run the fixes with 2.5 to
    // reproduce the VB.
    let fixed: Vec<CurveStatus> = {
        let s25 = BalanceSettings { crown: 2.5, scale_second_twice: true, ..s };
        let mut run = plain.clone();
        for k in 0..run.len() - 1 {
            let (l, r) = run.split_at_mut(k + 1);
            let (a, b) = (&mut l[k], &mut r[0]);
            if a.clash_out {
                let _ = if a.dir == b.dir { fix_same_direction(a, b, &s25) } else { direct_rotation(a, b, &s25) };
            }
        }
        run.into_iter().map(CurveStatus::Balanced).collect()
    };
    let mut rep = Report { rows: rows.len(), plain_ends: 0, plain_bad: vec![], touched_ends: 0, touched_bad: vec![] };
    // The TBL is written rounded to 0.01.
    let near = |a: f64, b: f64| (a - b).abs() <= 0.02;
    for (i, r) in rows.iter().enumerate() {
        let CurveStatus::Balanced(f) = &fixed[i] else { continue };
        let p = &plain[i];
        for entry in [true, false] {
            let (code, rout, roff, pct, edge) = if entry { (r.s(23), 8, 9, 10, 17) } else { (r.s(24), 11, 12, 13, 18) };
            let untouched = code.is_empty() && near(r.n(roff), r.n(6)) && near(r.n(7), r.n(rout));
            let (e, g) = if untouched { (p, p) } else { (f, f) };
            let (e_rout, e_roff, e_pct) = if entry {
                (e.rout_in, e.roff_in, e.pct_in)
            } else {
                (e.rout_out, e.roff_out, e.pct_out)
            };
            let edge_got = if entry { g.begin } else { g.finish };
            let got = [("rout", e_rout, r.n(rout)), ("roff", e_roff, r.n(roff)), ("pct", e_pct, r.n(pct)), ("edge", edge_got, r.n(edge))];
            let mut miss = vec![];
            for (n, a, b) in got {
                if !near(a, b) {
                    miss.push(format!("{n} engine {a:.3} vs VB {b:.3}"));
                }
            }
            let line = format!("row {} {} [{}]: {}", i + 1, if entry { "entry" } else { "exit" }, code, miss.join("; "));
            if untouched {
                rep.plain_ends += 1;
                if !miss.is_empty() {
                    rep.plain_bad.push(line);
                }
            } else {
                rep.touched_ends += 1;
                if !miss.is_empty() {
                    rep.touched_bad.push(line);
                }
            }
        }
    }
    Some(rep)
}

#[test]
fn chaparral_tbl_matches_the_vb() {
    let Some(rep) = compare() else {
        eprintln!("chaparral: extract.zip not found, skipped");
        return;
    };
    assert!(rep.rows > 0);
    if std::env::var("CHAPARRAL_REPORT").is_ok() {
        eprintln!("rows {}; plain ends {} (bad {}); touched ends {} (differ {})", rep.rows, rep.plain_ends, rep.plain_bad.len(), rep.touched_ends, rep.touched_bad.len());
        for l in rep.plain_bad.iter().chain(&rep.touched_bad) {
            eprintln!("{l}");
        }
    }
    // Ends the VB did not touch must match to the table's rounding. Ends changed by the
    // pair fixes or by hand are reported only (see docs/vb6-port-notes.md).
    assert!(rep.plain_bad.is_empty(), "{} plain ends differ; run with CHAPARRAL_REPORT=1", rep.plain_bad.len());
    // Known: a CI end below the crown (the VB writes a negative runoff, the port 0), ends
    // typed by hand in the grid, and the cascade from them. A rise means a regression.
    assert!(rep.touched_bad.len() <= 15, "{} touched ends differ (known 15)", rep.touched_bad.len());
}
