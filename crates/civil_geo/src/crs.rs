// SPDX-License-Identifier: GPL-3.0-or-later
//! Coordinate reference systems and conversions between them.
//!
//! Built on `proj4rs` (a pure-Rust port of PROJ.4) with the EPSG → proj
//! string table of `crs-definitions`, so any EPSG code PROJ knew in its
//! `epsg` file works: UTM zones (WGS84 326xx/327xx, NAD83 269xx,
//! NAD83(CSRS) 2955.. 3158..), MTM zones (NAD83 3218x, NAD83(CSRS)
//! 2945–2952), Lambert conformal conic (3979 Canada Atlas, 32198 Quebec,
//! 5460 El Salvador), Web Mercator 3857 and geographic 4326/4269/4617.
//!
//! **Datums.** Geographic coordinates are exchanged as lon/lat in
//! degrees. WGS84, NAD83 and NAD83(CSRS) are treated as the same datum:
//! PROJ's `+datum=NAD83` is a zero Helmert shift, and systems given with
//! an ellipsoid only (GRS80 for NAD83(CSRS), Clarke 1866 for
//! SIRGAS-ES2007) get no datum shift at all. The real NAD83(CSRS)–WGS84
//! (ITRF) offset of about 1–2 m in Canada is therefore ignored, which is
//! below the resolution of online imagery and DEMs; no grid shifts are
//! applied.

use crate::{BBox, GeoError, Result};
use proj4rs::transform::{Transform, TransformClosure};
use proj4rs::Proj;

/// WGS 84 geographic lon/lat (degrees).
pub const EPSG_WGS84: u32 = 4326;
/// WGS 84 / Pseudo-Mercator, the CRS of XYZ imagery tiles.
pub const EPSG_WEB_MERCATOR: u32 = 3857;
/// NAD83(CSRS) / Canada Atlas Lambert, used by NRCan's elevation COGs.
pub const EPSG_CANADA_ATLAS_LAMBERT: u32 = 3979;

/// A coordinate reference system: an EPSG code or a proj string.
#[derive(Debug, Clone)]
pub struct Crs {
    proj: Proj,
    epsg: Option<u32>,
    def: String,
}

impl Crs {
    /// The system of an EPSG code. Unknown codes are
    /// [`GeoError::UnknownEpsg`].
    pub fn from_epsg(code: u32) -> Result<Crs> {
        let c16 = u16::try_from(code).map_err(|_| GeoError::UnknownEpsg(code))?;
        let def = crs_definitions::from_code(c16).ok_or(GeoError::UnknownEpsg(code))?;
        let proj = build(&format!("EPSG:{code}"), def.proj4)?;
        Ok(Crs { proj, epsg: Some(code), def: def.proj4.to_string() })
    }

    /// The system of a PROJ.4 string such as
    /// `+proj=utm +zone=17 +datum=NAD83 +units=m`.
    pub fn from_proj_string(s: &str) -> Result<Crs> {
        let proj = build(s, s)?;
        Ok(Crs { proj, epsg: None, def: s.to_string() })
    }

    /// `"EPSG:2955"`, `"2955"` or a proj string.
    pub fn parse(s: &str) -> Result<Crs> {
        let t = s.trim();
        if let Some(rest) = t.strip_prefix("EPSG:").or_else(|| t.strip_prefix("epsg:")) {
            let code = rest.trim().parse::<u32>().map_err(|_| GeoError::Invalid(format!("bad EPSG code {t:?}")))?;
            return Crs::from_epsg(code);
        }
        if let Ok(code) = t.parse::<u32>() {
            return Crs::from_epsg(code);
        }
        Crs::from_proj_string(t)
    }

    pub fn wgs84() -> Crs {
        Crs::from_epsg(EPSG_WGS84).expect("EPSG:4326 is defined")
    }

    pub fn web_mercator() -> Crs {
        Crs::from_epsg(EPSG_WEB_MERCATOR).expect("EPSG:3857 is defined")
    }

    pub fn epsg(&self) -> Option<u32> {
        self.epsg
    }

    /// The proj string this system was built from.
    pub fn definition(&self) -> &str {
        &self.def
    }

    /// Coordinates are lon/lat in degrees (not easting/northing).
    pub fn is_geographic(&self) -> bool {
        self.proj.is_latlong()
    }

    /// Meters per unit of this system's coordinates (1 for projected
    /// systems in meters; feet give 0.3048...). Geographic systems have
    /// no fixed size: see [`Crs::meters_per_unit_at`].
    pub fn to_meter(&self) -> f64 {
        self.proj.to_meter()
    }

    /// Roughly how many meters one coordinate unit spans at `(x, y)`,
    /// east and north: the unit size for projected systems, and the
    /// degree length (shrinking with latitude for longitude) for
    /// geographic ones. Used to turn a target cell size in meters into a
    /// pixel size in a source raster's units.
    pub fn meters_per_unit_at(&self, _x: f64, y: f64) -> (f64, f64) {
        if self.is_geographic() {
            let lat = y.to_radians();
            let dlat = 111_132.954 - 559.822 * (2.0 * lat).cos() + 1.175 * (4.0 * lat).cos();
            let dlon = 111_412.84 * lat.cos() - 93.5 * (3.0 * lat).cos();
            (dlon.abs().max(1e-9), dlat)
        } else {
            let m = self.to_meter();
            (m, m)
        }
    }

    /// This system to WGS 84 lon/lat (degrees).
    pub fn to_lonlat(&self, x: f64, y: f64) -> Result<(f64, f64)> {
        transform(self, &Crs::wgs84(), x, y)
    }

    /// WGS 84 lon/lat (degrees) to this system.
    pub fn from_lonlat(&self, lon: f64, lat: f64) -> Result<(f64, f64)> {
        transform(&Crs::wgs84(), self, lon, lat)
    }

    /// Two systems are the same when they have the same EPSG code, or
    /// the same definition.
    pub fn same_as(&self, o: &Crs) -> bool {
        match (self.epsg, o.epsg) {
            (Some(a), Some(b)) => a == b,
            _ => self.def == o.def,
        }
    }
}

/// One point from `src` to `dst`. Geographic systems take and give
/// degrees. A point the projection cannot handle (a latitude beyond the
/// pole, a longitude far outside a UTM zone) is an error.
pub fn transform(src: &Crs, dst: &Crs, x: f64, y: f64) -> Result<(f64, f64)> {
    let mut p = [(x, y)];
    transform_many(src, dst, &mut p)?;
    let (x, y) = p[0];
    if x.is_finite() && y.is_finite() {
        Ok((x, y))
    } else {
        Err(GeoError::Proj(format!("point ({x}, {y}) cannot be converted from {} to {}", name(src), name(dst))))
    }
}

/// Many points from `src` to `dst`, in place. A point that cannot be
/// converted becomes `(NaN, NaN)` and the rest go on, so a grid
/// partly outside a projection's domain still resamples. The error is for
/// definitions proj cannot run at all.
pub fn transform_many(src: &Crs, dst: &Crs, pts: &mut [(f64, f64)]) -> Result<()> {
    let (si, so) = (src.is_geographic(), dst.is_geographic());
    let mut batch = Points { pts, deg_in: si, deg_out: so };
    proj4rs::transform::transform(&src.proj, &dst.proj, &mut batch)?;
    Ok(())
}

/// A box in `src` to the box of its (densified) outline in `dst`. The
/// outline is sampled `samples` times per edge (at least 2), so a box
/// whose edges curve in the target system is still covered. Boxes can
/// grow a lot between unlike projections; buffer the result by a cell or
/// two when it bounds a raster read.
pub fn transform_bbox(src: &Crs, dst: &Crs, b: &BBox, samples: usize) -> Result<BBox> {
    let n = samples.max(2);
    let mut pts = Vec::with_capacity(4 * n);
    for i in 0..n {
        let t = i as f64 / (n - 1) as f64;
        pts.push((b.min_x + t * b.width(), b.min_y));
        pts.push((b.min_x + t * b.width(), b.max_y));
        pts.push((b.min_x, b.min_y + t * b.height()));
        pts.push((b.max_x, b.min_y + t * b.height()));
    }
    transform_many(src, dst, &mut pts)?;
    BBox::of_points(&pts).ok_or_else(|| GeoError::Proj(format!("box {b:?} cannot be converted from {} to {}", name(src), name(dst))))
}

fn name(c: &Crs) -> String {
    match c.epsg {
        Some(e) => format!("EPSG:{e}"),
        None => c.def.clone(),
    }
}

/// proj4rs's `Proj` for a definition, with errors that name the system.
/// A datum that needs shift grids (NAD27: `+nadgrids=@conus,...`) is
/// refused by proj4rs, since no grids ship with this crate; the error
/// says so rather than converting 100 m off.
fn build(label: &str, def: &str) -> Result<Proj> {
    let fixed = with_inverse_flattening(def);
    Proj::from_proj_string(&fixed).map_err(|e| match e {
        proj4rs::errors::Error::NadGridNotAvailable => {
            let datum = def.split_whitespace().find_map(|t| t.strip_prefix("+datum=")).unwrap_or("its datum");
            GeoError::Proj(format!("{label}: {datum} needs datum shift grids that are not available; use a NAD83 or WGS 84 based system"))
        }
        e => GeoError::Proj(format!("{label}: {e}")),
    })
}

/// Ellipsoids PROJ defines by their minor axis, as `(name, a, b)`.
const MINOR_AXIS_ELLIPSOIDS: [(&str, f64, f64); 6] = [
    ("clrk66", 6_378_206.4, 6_356_583.8),
    ("mod_airy", 6_377_340.189, 6_356_034.446),
    ("new_intl", 6_378_157.5, 6_356_772.2),
    ("plessis", 6_376_523.0, 6_355_863.0),
    ("SEasia", 6_378_155.0, 6_356_773.320_5),
    ("walbeck", 6_376_896.0, 6_355_834.846_7),
];

/// Work around proj4rs 0.1.10 (`ellps.rs`, `SP_b`): an ellipsoid given
/// by its minor axis gets `f = (a - b) / b` instead of `(a - b) / a`,
/// which puts the Transverse Mercator (`tmerc`, `utm`, `etmerc`, all of
/// which use `f`) 80 m off on Clarke 1866. `lcc` and `merc` use `es`,
/// which is right. Adding an explicit `+rf=` makes proj4rs take the
/// shape from it. Definitions with `+rf`, `+f`, `+es` or `+e` are left as
/// they are.
fn with_inverse_flattening(def: &str) -> String {
    let mut a = None;
    let mut b = None;
    let mut ellps = None;
    for t in def.split_whitespace() {
        let Some(kv) = t.strip_prefix('+') else { continue };
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        match k {
            "rf" | "f" | "es" | "e" | "R" => return def.to_string(),
            "a" => a = v.parse::<f64>().ok(),
            "b" => b = v.parse::<f64>().ok(),
            "ellps" => ellps = Some(v),
            "datum" if ellps.is_none() => {
                ellps = match v {
                    "NAD27" => Some("clrk66"),
                    "ire65" => Some("mod_airy"),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    let (a, b) = match (a, b, ellps) {
        (Some(a), Some(b), _) => (a, b),
        (_, _, Some(name)) => match MINOR_AXIS_ELLIPSOIDS.iter().find(|e| e.0 == name) {
            Some(&(_, a, b)) => (a, b),
            None => return def.to_string(),
        },
        _ => return def.to_string(),
    };
    if a <= b || !(a - b).is_finite() {
        return def.to_string();
    }
    format!("{def} +rf={}", a / (a - b))
}

/// proj4rs works in radians for geographic systems; this converts at the
/// boundary and turns per-point failures into NaN.
struct Points<'a> {
    pts: &'a mut [(f64, f64)],
    deg_in: bool,
    deg_out: bool,
}

impl Transform for Points<'_> {
    fn transform_coordinates<F: TransformClosure>(&mut self, f: &mut F) -> proj4rs::errors::Result<()> {
        for p in self.pts.iter_mut() {
            let (mut x, mut y) = *p;
            if self.deg_in {
                x = x.to_radians();
                y = y.to_radians();
            }
            *p = match f(x, y, 0.0) {
                Ok((x, y, _)) if x.is_finite() && y.is_finite() => {
                    if self.deg_out {
                        (x.to_degrees(), y.to_degrees())
                    } else {
                        (x, y)
                    }
                }
                _ => (f64::NAN, f64::NAN),
            };
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
mod tests {
    use super::*;

    fn dms(d: f64, m: f64, s: f64) -> f64 {
        d.signum() * (d.abs() + m / 60.0 + s / 3600.0)
    }

    fn close(a: (f64, f64), b: (f64, f64), tol: f64) {
        assert!((a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol, "{a:?} vs {b:?} (tol {tol})");
    }

    // --- EPSG Guidance Note 7-2 worked examples (given to 0.01) ---

    #[test]
    fn gn72_transverse_mercator_british_national_grid() {
        // OSGB 1936 / British National Grid: Airy 1830, lat0 49N, lon0 2W, k0 0.9996012717.
        let bng = Crs::from_proj_string("+proj=tmerc +lat_0=49 +lon_0=-2 +k=0.9996012717 +x_0=400000 +y_0=-100000 +ellps=airy +units=m +no_defs").unwrap();
        let en = bng.from_lonlat(dms(0.0, 30.0, 0.0), dms(50.0, 30.0, 0.0)).unwrap();
        close(en, (577274.99, 69740.50), 0.01);
        let ll = bng.to_lonlat(577274.99, 69740.50).unwrap();
        close(ll, (0.5, 50.5), 1e-7);
    }

    #[test]
    fn gn72_lcc_2sp_texas_south_central() {
        // NAD27 / Texas South Central (Clarke 1866), US survey feet.
        let tx = Crs::from_proj_string("+proj=lcc +lat_1=28.383333333333333 +lat_2=30.283333333333333 +lat_0=27.833333333333333 +lon_0=-99 +x_0=609601.2192024384 +y_0=0 +ellps=clrk66 +to_meter=0.304800609601219 +no_defs").unwrap();
        let en = tx.from_lonlat(-96.0, 28.5).unwrap();
        close(en, (2963503.91, 254759.80), 0.01);
        close(tx.to_lonlat(2963503.91, 254759.80).unwrap(), (-96.0, 28.5), 1e-7);
    }

    #[test]
    fn gn72_lcc_1sp_jamaica() {
        // Jamaica 1969 / Jamaica National Grid (Clarke 1866).
        let jm = Crs::from_proj_string("+proj=lcc +lat_1=18 +lat_0=18 +lon_0=-77 +k_0=1 +x_0=250000 +y_0=150000 +ellps=clrk66 +units=m +no_defs").unwrap();
        let en = jm.from_lonlat(dms(-76.0, 56.0, 37.26), dms(17.0, 55.0, 55.80)).unwrap();
        close(en, (255966.58, 142493.51), 0.01);
    }

    #[test]
    fn gn72_web_mercator() {
        let wm = Crs::web_mercator();
        let en = wm.from_lonlat(dms(-100.0, 20.0, 0.0), dms(24.0, 22.0, 54.433)).unwrap();
        close(en, (-11169055.58, 2800000.00), 0.01);
        close(wm.to_lonlat(-11169055.58, 2800000.00).unwrap(), (dms(-100.0, 20.0, 0.0), dms(24.0, 22.0, 54.433)), 1e-7);
    }

    // --- Snyder, Map Projections: A Working Manual (USGS PP 1395), numerical examples (0.1 m) ---

    /// Snyder's TM numerical example (p. 269): Clarke 1866, zone 18,
    /// 40°30'N 73°30'W → x = 127 106.5 m from the CM, y = 4 484 124.4 m.
    /// This is the case proj4rs 0.1.10 gets 80 m wrong without
    /// `with_inverse_flattening` (minor-axis ellipsoids).
    #[test]
    fn snyder_utm_zone_18_clarke_1866() {
        for s in [
            "+proj=utm +zone=18 +ellps=clrk66 +units=m +no_defs",
            "+proj=tmerc +lon_0=-75 +k=0.9996 +x_0=500000 +ellps=clrk66 +units=m +no_defs",
            "+proj=tmerc +lon_0=-75 +k=0.9996 +x_0=500000 +a=6378206.4 +b=6356583.8 +units=m +no_defs",
        ] {
            let crs = Crs::from_proj_string(s).unwrap();
            let en = crs.from_lonlat(-73.5, 40.5).unwrap();
            close(en, (500000.0 + 127106.5, 4484124.4), 0.1);
            let want = snyder_tm(6378206.4, 294.9786982, 0.0, -75.0, 0.9996, 500000.0, 0.0, -73.5, 40.5);
            close(en, want, 0.001);
        }
    }

    #[test]
    fn nad27_is_refused_with_a_clear_message() {
        // NAD27 needs shift grids proj4rs does not have; it refuses the definition.
        let e = Crs::from_epsg(26718).unwrap_err().to_string();
        assert!(e.contains("EPSG:26718") && e.contains("NAD27") && e.contains("shift grids"), "{e}");
        let e = Crs::from_proj_string("+proj=utm +zone=18 +datum=NAD27").unwrap_err().to_string();
        assert!(e.contains("NAD27 needs datum shift grids"), "{e}");
    }

    #[test]
    fn inverse_flattening_fix_only_touches_minor_axis_definitions() {
        assert_eq!(with_inverse_flattening("+proj=utm +zone=11 +ellps=GRS80"), "+proj=utm +zone=11 +ellps=GRS80");
        assert_eq!(with_inverse_flattening("+proj=tmerc +a=6378206.4 +rf=294.9786982"), "+proj=tmerc +a=6378206.4 +rf=294.9786982");
        assert_eq!(with_inverse_flattening("+proj=merc +a=6378137 +b=6378137"), "+proj=merc +a=6378137 +b=6378137");
        let f = with_inverse_flattening("+proj=utm +zone=18 +ellps=clrk66");
        assert!(f.starts_with("+proj=utm +zone=18 +ellps=clrk66 +rf=294.97869"), "{f}");
        let f = with_inverse_flattening("+proj=lcc +a=6378206.4 +b=6356583.8");
        assert!(f.ends_with("+rf=294.9786982138982"), "{f}");
    }

    #[test]
    fn snyder_lcc_2sp_clarke_1866() {
        let lcc = Crs::from_proj_string("+proj=lcc +lat_1=33 +lat_2=45 +lat_0=23 +lon_0=-96 +x_0=0 +y_0=0 +ellps=clrk66 +units=m +no_defs").unwrap();
        let en = lcc.from_lonlat(-75.0, 35.0).unwrap();
        close(en, (1894410.9, 1564649.5), 0.1);
    }

    // --- Independent check of UTM/MTM against Snyder's series (8-9, 8-10, 3-21) to 1 mm ---

    /// Snyder's Transverse Mercator forward series on an ellipsoid: valid
    /// to the mm within a few degrees of the central meridian.
    fn snyder_tm(a: f64, inv_f: f64, lat0: f64, lon0: f64, k0: f64, fe: f64, fn_: f64, lon: f64, lat: f64) -> (f64, f64) {
        let f = 1.0 / inv_f;
        let e2 = 2.0 * f - f * f;
        let ep2 = e2 / (1.0 - e2);
        let (phi, lam, lam0, phi0) = (lat.to_radians(), lon.to_radians(), lon0.to_radians(), lat0.to_radians());
        let n = a / (1.0 - e2 * phi.sin().powi(2)).sqrt();
        let t = phi.tan().powi(2);
        let c = ep2 * phi.cos().powi(2);
        let aa = (lam - lam0) * phi.cos();
        let m = |p: f64| {
            a * ((1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2.powi(3) / 256.0) * p
                - (3.0 * e2 / 8.0 + 3.0 * e2 * e2 / 32.0 + 45.0 * e2.powi(3) / 1024.0) * (2.0 * p).sin()
                + (15.0 * e2 * e2 / 256.0 + 45.0 * e2.powi(3) / 1024.0) * (4.0 * p).sin()
                - (35.0 * e2.powi(3) / 3072.0) * (6.0 * p).sin())
        };
        let x = k0 * n * (aa + (1.0 - t + c) * aa.powi(3) / 6.0 + (5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * ep2) * aa.powi(5) / 120.0);
        let y = k0
            * (m(phi) - m(phi0)
                + n * phi.tan() * (aa * aa / 2.0 + (5.0 - t + 9.0 * c + 4.0 * c * c) * aa.powi(4) / 24.0 + (61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * ep2) * aa.powi(6) / 720.0));
        (fe + x, fn_ + y)
    }

    const GRS80: (f64, f64) = (6378137.0, 298.257222101);
    const WGS84: (f64, f64) = (6378137.0, 298.257223563);

    #[test]
    fn utm_and_mtm_zones_match_snyder_series_to_mm() {
        // (EPSG, lon0, k0, FE, ellipsoid, test points) — Canada and El Salvador.
        let cases: [(u32, f64, f64, f64, (f64, f64), &[(f64, f64)]); 6] = [
            (2955, -117.0, 0.9996, 500000.0, GRS80, &[(-118.5, 53.5), (-115.2, 50.9), (-117.0, 60.0)]), // NAD83(CSRS) UTM 11N (Alberta)
            (26917, -81.0, 0.9996, 500000.0, GRS80, &[(-79.38, 43.65), (-82.9, 42.3)]),              // NAD83 UTM 17N (Toronto, Windsor)
            (2950, -73.5, 0.9999, 304800.0, GRS80, &[(-73.57, 45.5), (-71.21, 46.81)]),              // NAD83(CSRS) MTM 8 (Montreal, Quebec)
            (2952, -79.5, 0.9999, 304800.0, GRS80, &[(-79.38, 43.65)]),                              // NAD83(CSRS) MTM 10 (Toronto)
            (32616, -87.0, 0.9996, 500000.0, WGS84, &[(-89.19, 13.69), (-88.0, 13.9)]),              // WGS84 UTM 16N (San Salvador)
            (3158, -99.0, 0.9996, 500000.0, GRS80, &[(-97.14, 49.9), (-101.0, 52.0)]),               // NAD83(CSRS) UTM 14N (Winnipeg)
        ];
        for (code, lon0, k0, fe, (a, invf), pts) in cases {
            let crs = Crs::from_epsg(code).unwrap();
            assert!(!crs.is_geographic());
            for &(lon, lat) in pts {
                let got = crs.from_lonlat(lon, lat).unwrap();
                let want = snyder_tm(a, invf, 0.0, lon0, k0, fe, 0.0, lon, lat);
                close(got, want, 0.001);
                close(crs.to_lonlat(got.0, got.1).unwrap(), (lon, lat), 1e-9);
            }
        }
    }

    #[test]
    fn utm_central_meridian_and_equator() {
        let z31 = Crs::from_epsg(32631).unwrap();
        close(z31.from_lonlat(3.0, 0.0).unwrap(), (500000.0, 0.0), 1e-6);
        // Northing on the central meridian is k0 times the meridian arc (Snyder 3-21,
        // a series good to a few tenths of a mm).
        let want = snyder_tm(WGS84.0, WGS84.1, 0.0, 3.0, 0.9996, 500000.0, 0.0, 3.0, 45.0);
        close(z31.from_lonlat(3.0, 45.0).unwrap(), want, 1e-3);
    }

    // --- Lambert systems the users have: round trips and sanity ---

    #[test]
    fn canada_atlas_lambert_3979_round_trip_and_origin() {
        let lcc = Crs::from_epsg(EPSG_CANADA_ATLAS_LAMBERT).unwrap();
        // The projection origin (49N 95W) maps to (0, 0).
        close(lcc.from_lonlat(-95.0, 49.0).unwrap(), (0.0, 0.0), 1e-6);
        for &(lon, lat) in &[(-113.5, 53.5), (-73.57, 45.5), (-123.1, 49.3), (-63.6, 44.65), (-95.0, 60.0)] {
            let (x, y) = lcc.from_lonlat(lon, lat).unwrap();
            close(lcc.to_lonlat(x, y).unwrap(), (lon, lat), 1e-9);
        }
        // East of the central meridian is +x; north of 49N on it is +y.
        let (x, y) = lcc.from_lonlat(-73.57, 55.0).unwrap();
        assert!(x > 0.0 && y > 0.0);
    }

    #[test]
    fn el_salvador_5460_origin_and_round_trip() {
        let es = Crs::from_epsg(5460).unwrap();
        // 1SP: the origin is at (FE, FN) = (500000, 295809.184).
        close(es.from_lonlat(-89.0, 13.0 + 47.0 / 60.0).unwrap(), (500000.0, 295809.184), 1e-3);
        let (x, y) = es.from_lonlat(-89.19, 13.69).unwrap();
        close(es.to_lonlat(x, y).unwrap(), (-89.19, 13.69), 1e-9);
        // Agrees with the 1SP definition in proj terms.
        let def = Crs::from_proj_string("+proj=lcc +lat_1=13.7833333333333 +lat_0=13.7833333333333 +lon_0=-89 +k_0=0.99996704 +x_0=500000 +y_0=295809.184 +ellps=clrk66 +units=m +no_defs").unwrap();
        close(def.from_lonlat(-89.19, 13.69).unwrap(), (x, y), 1e-6);
    }

    #[test]
    fn quebec_lambert_32198_round_trip() {
        let q = Crs::from_epsg(32198).unwrap();
        close(q.from_lonlat(-68.5, 44.0).unwrap(), (0.0, 0.0), 1e-6);
        let (x, y) = q.from_lonlat(-73.57, 45.5).unwrap();
        close(q.to_lonlat(x, y).unwrap(), (-73.57, 45.5), 1e-9);
    }

    #[test]
    fn projected_to_projected_goes_through_geographic() {
        let utm = Crs::from_epsg(2955).unwrap();
        let wm = Crs::web_mercator();
        let (lon, lat) = (-113.5, 53.5);
        let (e, n) = utm.from_lonlat(lon, lat).unwrap();
        let (x, y) = transform(&utm, &wm, e, n).unwrap();
        close((x, y), wm.from_lonlat(lon, lat).unwrap(), 1e-6);
        close(transform(&wm, &utm, x, y).unwrap(), (e, n), 1e-6);
    }

    #[test]
    fn nad83_and_wgs84_are_the_same_datum_here() {
        let nad = Crs::from_epsg(4269).unwrap();
        let csrs = Crs::from_epsg(4617).unwrap();
        assert!(nad.is_geographic() && csrs.is_geographic());
        close(transform(&nad, &Crs::wgs84(), -75.0, 45.0).unwrap(), (-75.0, 45.0), 1e-9);
        close(transform(&csrs, &Crs::wgs84(), -75.0, 45.0).unwrap(), (-75.0, 45.0), 1e-9);
        // NAD83 UTM and NAD83(CSRS) UTM of the same zone agree to the mm.
        let a = Crs::from_epsg(26911).unwrap();
        let b = Crs::from_epsg(2955).unwrap();
        close(a.from_lonlat(-113.5, 53.5).unwrap(), b.from_lonlat(-113.5, 53.5).unwrap(), 1e-3);
    }

    #[test]
    fn unknown_epsg_names_the_code() {
        let e = Crs::from_epsg(999999).unwrap_err();
        assert_eq!(e.to_string(), "unknown coordinate system EPSG:999999");
        let e = Crs::from_epsg(1).unwrap_err();
        assert!(matches!(e, GeoError::UnknownEpsg(1)));
        assert!(Crs::parse("EPSG:2955").unwrap().epsg() == Some(2955));
        assert!(Crs::parse("2956").unwrap().epsg() == Some(2956));
        assert!(Crs::parse("EPSG:abc").is_err());
    }

    #[test]
    fn bad_points_become_nan_in_batches_and_errors_alone() {
        let utm = Crs::from_epsg(32631).unwrap();
        let mut pts = [(3.0, 0.0), (3.0, 95.0), (4.0, 10.0)];
        transform_many(&Crs::wgs84(), &utm, &mut pts).unwrap();
        close(pts[0], (500000.0, 0.0), 1e-6);
        assert!(pts[1].0.is_nan() && pts[1].1.is_nan());
        assert!(pts[2].0.is_finite());
        assert!(utm.from_lonlat(3.0, 95.0).is_err());
    }

    #[test]
    fn bbox_transform_covers_curved_edges() {
        let utm = Crs::from_epsg(2955).unwrap();
        let b = BBox::new(300000.0, 5900000.0, 700000.0, 6300000.0);
        let g = transform_bbox(&utm, &Crs::wgs84(), &b, 2).unwrap();
        let g9 = transform_bbox(&utm, &Crs::wgs84(), &b, 9).unwrap();
        // Densifying can only grow the box (the top edge bows north).
        assert!(g9.max_y >= g.max_y && g9.min_y <= g.min_y);
        assert!(g.min_x < -117.0 && g.max_x > -117.0);
        assert!(g.min_y > 53.0 && g.max_y < 57.0);
    }

    #[test]
    fn meters_per_unit() {
        let wgs = Crs::wgs84();
        let (dx, dy) = wgs.meters_per_unit_at(-113.5, 53.5);
        assert!((dy - 111_300.0).abs() < 200.0, "{dy}");
        assert!((dx - 111_412.84 * 53.5f64.to_radians().cos()).abs() < 100.0, "{dx}");
        assert_eq!(Crs::from_epsg(2955).unwrap().meters_per_unit_at(0.0, 0.0), (1.0, 1.0));
    }
}
