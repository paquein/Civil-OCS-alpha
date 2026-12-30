// SPDX-License-Identifier: GPL-3.0-or-later
//! Bearings as surveyors write them, to the whole second.
//!
//! - **Quadrant bearing**: `N 45°30'15" E`: the angle from north or south
//!   towards east or west, 0° to 90°. Due east is `N 90°00'00" E`, due
//!   south `S 0°00'00" E`, due west `S 90°00'00" W`, due north
//!   `N 0°00'00" E`. Spanish texts write west as `O` (Oeste).
//! - **Azimuth**: `45°30'15"` clockwise from north, 0° to 360°.
//!
//! The azimuth is rounded to the whole second first (59.6" carries into
//! the next minute, 59'59.6" into the next degree), then split into its
//! quadrant, so a rounded bearing never reads 60".

use super::geom::{azimuth, P2};

const FULL: i64 = 360 * 3600;

/// An azimuth (radians) as whole seconds, 0 ≤ s < 1 296 000.
pub fn seconds(az: f64) -> i64 {
    ((az.to_degrees() * 3600.0).round() as i64).rem_euclid(FULL)
}

/// Whole seconds as `D°MM'SS"`.
pub fn dms(secs: i64) -> String {
    let s = secs.abs();
    format!("{}{}°{:02}'{:02}\"", if secs < 0 { "-" } else { "" }, s / 3600, s / 60 % 60, s % 60)
}

/// Degrees (any sign) as `D°MM'SS"` to the whole second.
pub fn dms_deg(deg: f64) -> String {
    dms((deg * 3600.0).round() as i64)
}

/// The language a text is written in (`LANG=en|es`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" | "english" | "eng" => Some(Self::En),
            "es" | "spanish" | "español" | "espanol" | "spa" => Some(Self::Es),
            _ => None,
        }
    }
    pub fn token(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }
}

/// An azimuth (radians) as a quadrant bearing, `N 45°30'15" E`.
pub fn quadrant(az: f64) -> String {
    quadrant_in(az, Lang::En)
}

/// [`quadrant`] in `lang` (Spanish writes west `O`).
pub fn quadrant_in(az: f64, lang: Lang) -> String {
    let s = seconds(az);
    let (ns, ew, angle) = match s {
        x if x <= 90 * 3600 => ("N", "E", x),
        x if x <= 180 * 3600 => ("S", "E", 180 * 3600 - x),
        x if x <= 270 * 3600 => ("S", "W", x - 180 * 3600),
        x => ("N", "W", FULL - x),
    };
    let ew = if ew == "W" && lang == Lang::Es { "O" } else { ew };
    format!("{ns} {} {ew}", dms(angle))
}

/// An azimuth (radians) as `D°MM'SS"`, 0° to 360°.
pub fn azimuth_text(az: f64) -> String {
    dms(seconds(az))
}

/// The bearing of the course from `a` to `b`.
pub fn of_course(a: P2, b: P2) -> f64 {
    azimuth([b[0] - a[0], b[1] - a[1]])
}

/// A typed bearing: a quadrant bearing (`N45-30-15E`, `N 45°30'15" E`,
/// `S 10 W`, west also `O`) or an azimuth in decimal degrees (`45.5`) or
/// `D-M-S` (`45-30-15`). Radians from north, clockwise.
pub fn parse(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_uppercase();
    if t.is_empty() {
        return None;
    }
    let first = t.chars().next()?;
    let last = t.chars().last()?;
    let (quad, body) = if matches!(first, 'N' | 'S') && matches!(last, 'E' | 'W' | 'O') {
        (Some((first, last)), &t[1..t.len() - 1])
    } else {
        (None, t.as_str())
    };
    let nums: Vec<f64> = body.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|x| !x.is_empty()).map(|x| x.parse::<f64>()).collect::<Result<_, _>>().ok()?;
    if nums.is_empty() || nums.len() > 3 {
        return None;
    }
    if nums.len() > 1 && nums[1..].iter().any(|x| *x >= 60.0) {
        return None;
    }
    let deg = nums[0] + nums.get(1).copied().unwrap_or(0.0) / 60.0 + nums.get(2).copied().unwrap_or(0.0) / 3600.0;
    let az = match quad {
        None => {
            if !(0.0..=360.0).contains(&deg) {
                return None;
            }
            deg
        }
        Some((ns, ew)) => {
            if deg > 90.0 {
                return None;
            }
            match (ns, ew) {
                ('N', 'E') => deg,
                ('S', 'E') => 180.0 - deg,
                ('S', _) => 180.0 + deg,
                _ => 360.0 - deg,
            }
        }
    };
    Some(az.to_radians().rem_euclid(std::f64::consts::TAU))
}
