// SPDX-License-Identifier: GPL-3.0-or-later
//! Live smoke test for the terrain pipeline (not run by `cargo test`):
//! find the elevation COGs for a small area (NRCan CanElevation through
//! its STAC API, or Copernicus GLO-30 tiles), read the windows they need
//! and merge them onto a grid in a projected CRS. Prints what each layer
//! gave and the elevation range, and optionally writes an ESRI ASCII grid.
//!
//! ```text
//! cargo run -p civil_geo --example terrain_smoke -- <canada|copernicus> <epsg> <e1,n1,e2,n2> <cell m> [out.asc]
//! ```

use civil_geo::crs::{transform_bbox, Crs};
use civil_geo::resample::TargetGrid;
use civil_geo::terrain::{self, DemFetch, HttpDem};
use civil_geo::BBox;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: terrain_smoke <canada|copernicus> <epsg> <e1,n1,e2,n2> <cell> [out.asc]");
        std::process::exit(2);
    }
    let which = args[0].as_str();
    let epsg: u32 = args[1].parse().expect("epsg");
    let nums: Vec<f64> = args[2].split(',').map(|s| s.parse().expect("box")).collect();
    let cell: f64 = args[3].parse().expect("cell");
    let out = args.get(4).map(std::path::PathBuf::from);
    let crs = Crs::from_epsg(epsg).expect("crs");
    let area = BBox::new(nums[0], nums[1], nums[2], nums[3]);
    let lonlat = transform_bbox(&crs, &Crs::wgs84(), &area, 16).expect("lonlat");
    println!("area {:?} = lon/lat {:?}", area, lonlat);
    let fetch = HttpDem::new(Duration::from_secs(120));
    let t0 = Instant::now();
    // (label, url, crs override)
    let mut plans: Vec<(String, String, Option<Crs>)> = Vec::new();
    match which {
        "canada" => {
            let collections = ["hrdem-lidar", "hrdem-mosaic-1m", "hrdem-mosaic-2m", "mrdem-30"];
            let url = terrain::stac_search_url("https://datacube.services.geo.ca/stac/api/", &collections, &lonlat, 100);
            println!("STAC: {url}");
            let text = fetch.get_text(&url).expect("stac");
            let items = terrain::parse_stac_search(&text, "dtm").expect("parse");
            println!("{} items with a dtm asset ({:.1} s)", items.len(), t0.elapsed().as_secs_f64());
            for c in collections {
                let mut mine: Vec<_> = items.iter().filter(|i| i.collection == c).collect();
                mine.sort_by(|a, b| b.datetime.cmp(&a.datetime));
                for i in mine {
                    println!("  {} {} epsg {:?} {} {:?}", i.collection, i.id, i.epsg, i.url, i.datetime);
                    plans.push((format!("{} {}", i.collection, i.id), i.url.clone(), i.epsg.and_then(|e| Crs::from_epsg(e).ok())));
                }
            }
        }
        _ => {
            for t in terrain::copernicus_tiles(&lonlat) {
                println!("  tile {} {}", t.name, t.url);
                plans.push((t.name, t.url, Some(Crs::wgs84())));
            }
        }
    }
    let grid = TargetGrid::covering(&area, cell / crs.to_meter()).expect("grid");
    println!("grid {} x {} at {} ({} nodes)", grid.ncols, grid.nrows, cell, grid.len());
    // As the plugin does: each file opened only while nodes are still empty.
    let merged = terrain::merge_lazy(
        &grid,
        &crs,
        &plans,
        |(label, url, c)| {
            let t = Instant::now();
            let r = fetch.open_tiff(url, label, c.clone());
            match &r {
                Ok(Some(l)) => println!("opened {label}: pixel {} ({:.1} s)", l.pixel_size(), t.elapsed().as_secs_f64()),
                Ok(None) => println!("absent (404): {label}"),
                Err(e) => println!("FAILED to open {label}: {e}"),
            }
            r
        },
        |d, t| {
            println!("  file {d} of {t} done at {:.1} s", t0.elapsed().as_secs_f64());
            true
        },
    )
    .expect("merge");
    for ((label, _, _), n) in plans.iter().zip(&merged.nodes) {
        println!("layer {label}: {n} nodes");
    }
    println!("absent {:?} skipped (not needed) {:?}", merged.absent, merged.skipped);
    let vals: Vec<f64> = merged.z.iter().flatten().copied().collect();
    let (lo, hi) = vals.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v)));
    let mean = vals.iter().sum::<f64>() / vals.len().max(1) as f64;
    println!("nodes with data {} missing {} elevation {lo:.2}..{hi:.2} mean {mean:.2} in {:.1} s", vals.len(), merged.missing, t0.elapsed().as_secs_f64());
    // The centre node and its four neighbours, for a sanity check against a map.
    let (r, c) = (grid.nrows / 2, grid.ncols / 2);
    let (x, y) = grid.node(r, c);
    let (lon, lat) = crs.to_lonlat(x, y).unwrap();
    println!("centre node ({x:.1}, {y:.1}) = lon {lon:.5} lat {lat:.5}: z {:?}", merged.z[r * grid.ncols + c]);
    if let Some(out) = out {
        let mut s = format!("ncols {}\nnrows {}\nxllcenter {}\nyllcenter {}\ncellsize {}\nNODATA_value -9999\n", grid.ncols, grid.nrows, grid.x0, grid.y0, grid.dx);
        for r in 0..grid.nrows {
            let row: Vec<String> = (0..grid.ncols).map(|c| merged.z[r * grid.ncols + c].map_or("-9999".to_string(), |z| format!("{z:.2}"))).collect();
            s.push_str(&row.join(" "));
            s.push('\n');
        }
        std::fs::write(&out, s).expect("write");
        println!("wrote {}", out.display());
    }
}
