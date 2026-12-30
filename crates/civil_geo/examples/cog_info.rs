// SPDX-License-Identifier: GPL-3.0-or-later
//! Smoke check against a real GeoTIFF (file path or URL): print what the
//! header says, and the elevation at a lon/lat read from the smallest
//! window around it.
//!
//! `cargo run -p civil_geo --example cog_info -- <path-or-url> [lon lat] [cell]`

use civil_geo::crs::Crs;
use civil_geo::geotiff::GeoTiff;
use civil_geo::resample::{grid_from_geotiff, TargetGrid};
use civil_geo::source::TiffSource;
use civil_geo::BBox;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(src) = args.first() else {
        eprintln!("usage: cog_info <path-or-url> [lon lat] [cell]");
        std::process::exit(2);
    };
    let lonlat = (args.get(1).and_then(|s| s.parse().ok()), args.get(2).and_then(|s| s.parse().ok()));
    let cell: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(30.0);
    let r = if src.starts_with("http://") || src.starts_with("https://") {
        GeoTiff::open_url(src).and_then(|mut t| run(&mut t, lonlat, cell))
    } else {
        GeoTiff::open_path(std::path::Path::new(src)).and_then(|mut t| run(&mut t, lonlat, cell))
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run<R: TiffSource>(t: &mut GeoTiff<R>, lonlat: (Option<f64>, Option<f64>), cell: f64) -> civil_geo::Result<()> {
    let i = t.info().clone();
    println!("size      {} x {}  {:?}", i.width, i.height, i.sample);
    println!("epsg      {:?}  geographic {}  pixel-is-point {}", i.epsg, i.geographic, i.pixel_is_point);
    println!("citation  {:?}", i.citation);
    println!("nodata    {:?}", i.nodata);
    println!("transform {:?}", i.transform);
    println!("bbox      {:?}", i.bbox());
    for (k, l) in t.levels().iter().enumerate() {
        println!(
            "level {k}: ifd {} {}x{} px {:?} {} {}x{} compression {} predictor {}",
            l.ifd,
            l.width,
            l.height,
            l.pixel_size(),
            if l.tiled { "tiles" } else { "strips" },
            l.chunk_w,
            l.chunk_h,
            l.compression,
            l.predictor
        );
    }
    let (Some(lon), Some(lat)) = lonlat else { return Ok(()) };
    let src = t.info().crs()?;
    let (x, y) = src.from_lonlat(lon, lat)?;
    println!("point     lon {lon} lat {lat} -> ({x}, {y}) in the file's CRS");
    let (px, py) = t.levels()[0].pixel_size();
    let r = t.read_window(&BBox::new(x - 2.0 * px, y - 2.0 * py, x + 2.0 * px, y + 2.0 * py), None)?;
    println!("window    {}x{} valid {} min/max {:?}", r.width, r.height, r.valid_count(), r.min_max());
    println!("bilinear  {:?}", r.sample_bilinear(x, y));
    println!("nearest   {:?}", r.sample_nearest(x, y));
    // A small grid in the local UTM zone, as step 3 would build it.
    let zone = ((lon + 180.0) / 6.0).floor() as u32 + 1;
    let epsg = if lat >= 0.0 { 32600 + zone } else { 32700 + zone };
    let utm = Crs::from_epsg(epsg)?;
    let (e, n) = utm.from_lonlat(lon, lat)?;
    let g = TargetGrid::covering(&BBox::new(e - 5.0 * cell, n - 5.0 * cell, e + 5.0 * cell, n + 5.0 * cell), cell)?;
    let z = grid_from_geotiff(t, &g, &utm, None)?;
    let valid = z.iter().filter(|v| v.is_some()).count();
    let (lo, hi) = z.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    println!("grid      EPSG:{epsg} {}x{} at {cell} m: {valid} of {} nodes, z {lo:.2}..{hi:.2}", g.ncols, g.nrows, g.len());
    let mid = z[(g.nrows / 2) * g.ncols + g.ncols / 2];
    println!("grid mid  {mid:?}");
    Ok(())
}
