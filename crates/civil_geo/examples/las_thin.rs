// SPDX-License-Identifier: GPL-3.0-or-later
//! Smoke check and timing of the LAS/LAZ thinning `RD_LASIMPORT` uses,
//! without a host: the header, the classes, and the thinned point count.
//!
//! `cargo run --release -p civil_geo --example las_thin -- <file> [cell] [ground|all]`
//!
//! `--synth <out.las|.laz> <points>` first writes a synthetic cloud (rolling
//! ground, 70 % class 2) to time against, e.g. into `~/.cache`.

use civil_geo::lidar::{las_info, sample_classes, thin_las, thousands, ClassFilter, ThinOptions};
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--synth") {
        let (Some(out), Some(n)) = (args.get(1), args.get(2).and_then(|s| s.parse::<u64>().ok())) else {
            eprintln!("usage: las_thin --synth <out.las|.laz> <points>");
            std::process::exit(2);
        };
        synth(Path::new(out), n);
        return;
    }
    let Some(file) = args.first() else {
        eprintln!("usage: las_thin <file> [cell] [ground|all]");
        std::process::exit(2);
    };
    let cell: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0.5);
    let classes = if args.get(2).is_some_and(|s| s == "all") { ClassFilter::All } else { ClassFilter::Ground };
    if let Err(e) = run(Path::new(file), cell, classes) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(path: &Path, cell: f64, classes: ClassFilter) -> civil_geo::Result<()> {
    let t = Instant::now();
    let i = las_info(path)?;
    println!(
        "LAS {}.{} format {}{}, {} points, {} bytes each; x {:.3}..{:.3} y {:.3}..{:.3} z {:.3}..{:.3}",
        i.version.0,
        i.version.1,
        i.point_format,
        if i.compressed { " (LAZ)" } else { "" },
        thousands(i.points),
        i.record_len,
        i.min[0],
        i.max[0],
        i.min[1],
        i.max[1],
        i.min[2],
        i.max[2]
    );
    println!("scale {:?} offset {:?}; crs: {}", i.scale, i.offset, i.crs.describe());
    println!("header in {:.3} s", t.elapsed().as_secs_f64());
    let t = Instant::now();
    let (counts, seen) = sample_classes(path, 2_000_000)?;
    println!("classes over {} points in {:.2} s: {}", thousands(seen), t.elapsed().as_secs_f64(), counts.describe());
    let t = Instant::now();
    let mut fifth = 1;
    let thin = thin_las(path, &ThinOptions::new(cell, classes), |done, total| {
        while fifth < 5 && done * 5 >= total * fifth {
            println!("  {} % at {:.1} s", fifth * 20, t.elapsed().as_secs_f64());
            fifth += 1;
        }
        true
    })?;
    let secs = t.elapsed().as_secs_f64();
    println!(
        "thinned at {cell}: {} points from {} used of {} read ({} × {} cells, {:?}{}) in {secs:.2} s = {:.1} M points/s",
        thousands(thin.points.len() as u64),
        thousands(thin.used),
        thousands(thin.read),
        thin.ncols,
        thin.nrows,
        thin.keep,
        if thin.ground_fallback { ", ground fallback" } else { "" },
        thin.read as f64 / secs / 1e6
    );
    println!("classes: {}", thin.classes.describe());
    println!("peak memory: {}", peak_memory());
    Ok(())
}

/// A rolling 1.4 × 0.4 km ground with scattered points 0–15 m above it
/// (30 %, class 1), format 7 like a photogrammetry export.
fn synth(out: &Path, n: u64) {
    let mut b = las::Builder::from((1, 4));
    b.point_format = las::point::Format::new(7).expect("format 7");
    let t = |offset: f64| las::Transform { scale: 0.0001, offset };
    b.transforms = las::Vector { x: t(500_000.0), y: t(5_500_000.0), z: t(0.0) };
    let mut w = las::Writer::from_path(out, b.into_header().expect("header")).expect("writer");
    // A small xorshift: no dependency, the same file every time.
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) as f64 / (1u64 << 53) as f64
    };
    let started = Instant::now();
    for _ in 0..n {
        let (x, y) = (rnd() * 1400.0, rnd() * 400.0);
        let ground = 580.0 + 8.0 * (x / 300.0).sin() + 5.0 * (y / 120.0).cos();
        let up = rnd() < 0.3;
        let z = if up { ground + rnd() * 15.0 } else { ground + (rnd() - 0.5) * 0.05 };
        let class = las::point::Classification::new(if up { 1 } else { 2 }).expect("class");
        let point = las::Point { x: 500_000.0 + x, y: 5_500_000.0 + y, z, classification: class, gps_time: Some(0.0), color: Some(las::Color::new(100, 120, 90)), return_number: 1, number_of_returns: 1, ..Default::default() };
        w.write_point(point).expect("point");
    }
    w.close().expect("close");
    println!("wrote {} points to {} in {:.1} s", thousands(n), out.display(), started.elapsed().as_secs_f64());
}

/// The process's peak resident memory (Linux: `VmHWM` of /proc/self/status).
fn peak_memory() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmHWM:")).map(|l| l["VmHWM:".len()..].trim().to_string()))
        .unwrap_or_else(|| "unknown".into())
}
