// SPDX-License-Identifier: GPL-3.0-or-later
//! A LAS/LAZ writer for tests: synthetic clouds only, written into temp
//! directories (never real survey data).

use std::path::Path;

/// One point to write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub class: u8,
    pub withheld: bool,
}

/// A file to write.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// (major, minor): (1, 0) to (1, 4).
    pub version: (u8, u8),
    /// Point format 0 to 10 (one the version allows).
    pub format: u8,
    pub scale: [f64; 3],
    pub offset: [f64; 3],
    /// GeoTIFF keys naming this EPSG code (4326: geographic; else
    /// projected).
    pub epsg: Option<u16>,
    /// A WKT record (version 1.4).
    pub wkt: Option<String>,
    pub points: Vec<Pt>,
}

impl Default for Spec {
    fn default() -> Self {
        Self { version: (1, 2), format: 1, scale: [0.001; 3], offset: [500_000.0, 5_900_000.0, 0.0], epsg: None, wkt: None, points: Vec::new() }
    }
}

/// Write `spec` to `path`; a `.laz` extension compresses it.
pub fn write(path: &Path, spec: &Spec) {
    let mut b = las::Builder::from(spec.version);
    b.point_format = las::point::Format::new(spec.format).expect("point format");
    let t = |i: usize| las::Transform { scale: spec.scale[i], offset: spec.offset[i] };
    b.transforms = las::Vector { x: t(0), y: t(1), z: t(2) };
    b.generating_software = "civil_geo test_las".into();
    if let Some(epsg) = spec.epsg {
        // GeoKeyDirectory: version 1.1.0, two keys: the model type
        // (1 projected, 2 geographic) and the system's code.
        let geographic = epsg == 4326;
        let keys: [u16; 12] = [1, 1, 0, 2, 1024, 0, 1, if geographic { 2 } else { 1 }, if geographic { 2048 } else { 3072 }, 0, 1, epsg];
        b.vlrs.push(las::Vlr { user_id: "LASF_Projection".into(), record_id: 34735, description: "GeoKeyDirectoryTag".into(), data: keys.iter().flat_map(|k| k.to_le_bytes()).collect() });
    }
    if let Some(wkt) = &spec.wkt {
        b.has_wkt_crs = true;
        let mut data = wkt.clone().into_bytes();
        data.push(0);
        b.vlrs.push(las::Vlr { user_id: "LASF_Projection".into(), record_id: 2112, description: "OGC WKT".into(), data });
    }
    let header = b.into_header().expect("header");
    let format = *header.point_format();
    let mut w = las::Writer::from_path(path, header).expect("writer");
    for p in &spec.points {
        let mut point = las::Point {
            x: p.x,
            y: p.y,
            z: p.z,
            classification: las::point::Classification::new(p.class).expect("class"),
            is_withheld: p.withheld,
            return_number: 1,
            number_of_returns: 1,
            ..Default::default()
        };
        if format.has_gps_time {
            point.gps_time = Some(0.0);
        }
        if format.has_color {
            point.color = Some(las::Color::new(1, 2, 3));
        }
        if format.has_nir {
            point.nir = Some(4);
        }
        w.write_point(point).expect("point");
    }
    w.close().expect("close");
}
