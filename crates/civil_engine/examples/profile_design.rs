// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs the Profile Designer on text files, as the user's
//! `profile_designer.py` does, and prints its review and design:
//!
//!     cargo run -p civil_engine --example profile_design -- <ground.txt> [catchbasins.txt] [MAXGRADE=<%>]
//!
//! Both files hold "station elevation" lines (`#` comments). A profile
//! JSON from a project folder can be turned into such a file with its
//! `pvis` list. For trying a design outside OCS without a project.

use civil_engine::profile_designer::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(ground_path) = args.first() else {
        eprintln!("usage: profile_design <ground.txt> [catchbasins.txt] [MAXGRADE=<%>]");
        std::process::exit(2);
    };
    let mut params = DesignParams::default();
    let mut cb_path = None;
    for a in &args[1..] {
        match a.strip_prefix("MAXGRADE=") {
            Some(v) => params.max_grade = v.parse::<f64>().expect("MAXGRADE=<percent>") / 100.0,
            None => cb_path = Some(a.clone()),
        }
    }
    let ground = parse_ground(&std::fs::read_to_string(ground_path).expect("read the ground file")).expect("parse the ground file");
    let cbs = cb_path.map(|p| parse_catch_basins(&std::fs::read_to_string(&p).expect("read the catch basin file")).expect("parse the catch basin file"));
    match run_design(&ground, cbs.as_deref(), None, &params) {
        Ok(run) => {
            print!("{}", review_text(&run, &params));
            println!();
            print!("{}", design_txt(&run.pvis));
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
