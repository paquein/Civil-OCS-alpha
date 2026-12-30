// SPDX-License-Identifier: GPL-3.0-or-later
//! Live smoke test for the imagery pipeline (not run by `cargo test`):
//! fetch a few real tiles, resample them into a projected CRS and write
//! the picture with its world file.
//!
//! ```text
//! cargo run -p civil_geo --example imagery_smoke -- <template> <epsg> <e1,n1,e2,n2> <res m/px> <out.png> [key]
//! ```

use civil_geo::crs::Crs;
use civil_geo::imagery::{self, DiskCache, HttpFetch, Limits};
use civil_geo::rgb::Resampling;
use civil_geo::worldfile::{world_file_path, WorldFile};
use civil_geo::BBox;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 5 {
        eprintln!("usage: imagery_smoke <template> <epsg> <e1,n1,e2,n2> <res> <out.png> [key]");
        std::process::exit(2);
    }
    let template = &args[0];
    let epsg: u32 = args[1].parse().expect("epsg");
    let nums: Vec<f64> = args[2].split(',').map(|s| s.parse().expect("box")).collect();
    let res: f64 = args[3].parse().expect("res");
    let out = std::path::PathBuf::from(&args[4]);
    let key = args.get(5).map(String::as_str);
    let crs = Crs::from_epsg(epsg).expect("crs");
    let area = BBox::new(nums[0], nums[1], nums[2], nums[3]);
    let plan = imagery::plan(&area, &crs, res, &Limits::default()).expect("plan");
    println!("zoom {} tiles {} out {}x{} source res {:.2} m lat {:.3}", plan.zoom, plan.tiles.len(), plan.width, plan.height, plan.source_res, plan.lat);
    let reqs: Vec<_> = plan.tiles.iter().map(|t| (*t, imagery::tile_request(template, t, 256, key))).collect();
    println!("first: {}", reqs[0].1.display);
    let cache_dir = std::env::temp_dir().join("civil_geo_imagery_smoke_cache");
    let cache = DiskCache::new(&cache_dir, Duration::from_secs(86_400));
    let fetch = HttpFetch::new(Duration::from_secs(30));
    let t0 = Instant::now();
    let (tiles, rep) = imagery::fetch_tiles(&fetch, &reqs, Some(&cache), 6, Some(t0 + Duration::from_secs(120)), &mut |d, t| {
        if d == t || d % 10 == 0 {
            println!("  {d}/{t}");
        }
    })
    .expect("fetch");
    println!("fetched {} cached {} empty {} in {:.1} s", rep.fetched, rep.cached, rep.empty, t0.elapsed().as_secs_f64());
    let (m, mt) = imagery::mosaic(&tiles, plan.range, [0, 0, 0]).expect("mosaic");
    let t1 = Instant::now();
    let pic = imagery::reproject(&m, &mt, &Crs::web_mercator(), &crs, &plan.out, plan.width, plan.height, Resampling::Bilinear, [0, 0, 0]).expect("reproject");
    println!("reprojected in {:.2} s", t1.elapsed().as_secs_f64());
    std::fs::write(&out, pic.encode_png().expect("png")).expect("write");
    WorldFile::from_transform(&plan.out).write(&world_file_path(&out)).expect("world file");
    println!("wrote {} and {}", out.display(), world_file_path(&out).display());
}
