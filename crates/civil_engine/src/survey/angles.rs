// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey angles: typed and field-book angle texts in degrees-minutes-
//! seconds (packed `DDD.MMSS` or `D-M-S`), decimal degrees or gon, and
//! their display. Angles are radians inside; azimuths from north,
//! clockwise.

use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};

/// How plain angle numbers are read and how angles are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AngleUnit {
    /// Degrees, minutes and seconds; a plain number is packed `DDD.MMSS`.
    #[default]
    Dms,
    /// Decimal degrees.
    Deg,
    /// Gon (grads, 400 to the circle).
    Gon,
}

impl AngleUnit {
    pub const ALL: [AngleUnit; 3] = [AngleUnit::Dms, AngleUnit::Deg, AngleUnit::Gon];

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "DMS" => Some(Self::Dms),
            "DEG" | "DEGREES" | "DD" => Some(Self::Deg),
            "GON" | "GRAD" | "GRADS" => Some(Self::Gon),
            _ => None,
        }
    }
    pub fn token(self) -> &'static str {
        match self {
            Self::Dms => "DMS",
            Self::Deg => "DEG",
            Self::Gon => "GON",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Dms => "Degrees-minutes-seconds (plain numbers DDD.MMSS)",
            Self::Deg => "Decimal degrees",
            Self::Gon => "Gon (400 to the circle)",
        }
    }
}

/// Packed `DDD.MMSSss` (e.g. 87.3015 is 87°30'15") as degrees; `None`
/// when the minutes or seconds are 60 or more.
pub fn packed_dms(v: f64) -> Option<f64> {
    if !v.is_finite() {
        return None;
    }
    let a = v.abs();
    let d = a.trunc();
    // Rounded so 87.3015 is not 87.30149999.
    let frac = ((a - d) * 1e8).round() / 1e8;
    let m = (frac * 100.0 + 1e-9).trunc();
    let s = ((frac * 100.0 - m) * 100.0 * 1e6).round() / 1e6;
    if m >= 60.0 || s >= 60.0 {
        return None;
    }
    Some(v.signum() * (d + m / 60.0 + s / 3600.0))
}

/// An angle text as radians. `87-30-15`, `87°30'15.5"`, `87 30 15` are
/// D-M-S whatever the unit; a plain number is read in `unit` (packed
/// `DDD.MMSS` for DMS); a trailing `g` reads gon, `d` or `°` alone decimal
/// degrees. A leading `-` makes it negative.
pub fn parse_angle(text: &str, unit: AngleUnit) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(r) => (true, r.trim()),
        None => (false, t.strip_prefix('+').unwrap_or(t).trim()),
    };
    let lower = body.to_ascii_lowercase();
    let deg = if let Some(g) = lower.strip_suffix('g') {
        g.trim().parse::<f64>().ok()? * 0.9
    } else {
        let nums: Vec<&str> = lower.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|x| !x.is_empty()).collect();
        let plain = nums.len() == 1 && lower.chars().all(|c| c.is_ascii_digit() || c == '.');
        if plain {
            let v = nums[0].parse::<f64>().ok()?;
            match unit {
                AngleUnit::Dms => packed_dms(v)?,
                AngleUnit::Deg => v,
                AngleUnit::Gon => v * 0.9,
            }
        } else if nums.len() == 1 && (lower.ends_with('d') || lower.ends_with('°')) {
            nums[0].parse::<f64>().ok()?
        } else {
            if nums.is_empty() || nums.len() > 3 {
                return None;
            }
            let v: Vec<f64> = nums.iter().map(|x| x.parse::<f64>()).collect::<Result<_, _>>().ok()?;
            if v[1..].iter().any(|x| *x >= 60.0) {
                return None;
            }
            v[0] + v.get(1).copied().unwrap_or(0.0) / 60.0 + v.get(2).copied().unwrap_or(0.0) / 3600.0
        }
    };
    deg.is_finite().then(|| if neg { -deg } else { deg }.to_radians())
}

/// A deflection text: an angle with `R` (right, +) or `L` (left, −) at
/// either end; no letter reads right.
pub fn parse_deflection(text: &str, unit: AngleUnit) -> Option<f64> {
    let t = text.trim().to_ascii_uppercase();
    let (sign, body) = if let Some(b) = t.strip_suffix('L').or_else(|| t.strip_prefix('L')) {
        (-1.0, b.to_owned())
    } else if let Some(b) = t.strip_suffix('R').or_else(|| t.strip_prefix('R')) {
        (1.0, b.to_owned())
    } else {
        (1.0, t.clone())
    };
    parse_angle(&body, unit).map(|a| sign * a)
}

/// `a` in [0, 2π).
pub fn norm(a: f64) -> f64 {
    let r = a.rem_euclid(TAU);
    if r >= TAU - 1e-15 { 0.0 } else { r }
}

/// `a` in (−π, π].
pub fn norm_pm(a: f64) -> f64 {
    let r = norm(a);
    if r > PI { r - TAU } else { r }
}

/// An angle (radians) in `unit`: `87°30'15.0"`, `87.504167°` or
/// `97.22315g`.
pub fn format_angle(a: f64, unit: AngleUnit) -> String {
    let deg = a.to_degrees();
    match unit {
        AngleUnit::Dms => crate::format::format_dms(deg),
        AngleUnit::Deg => format!("{deg:.6}°"),
        AngleUnit::Gon => format!("{:.5}g", deg / 0.9),
    }
}

/// A small angle (a misclosure or correction) in seconds (`-12.3"`) or,
/// in gon, in centesimal seconds (`-38cc`).
pub fn format_small(a: f64, unit: AngleUnit) -> String {
    match unit {
        AngleUnit::Gon => format!("{:.1}cc", a.to_degrees() / 0.9 * 10_000.0),
        _ => format!("{:.1}\"", a.to_degrees() * 3600.0),
    }
}

/// An azimuth as a quadrant bearing (DMS) or, in gon, as a gon azimuth.
pub fn format_bearing(az: f64, unit: AngleUnit) -> String {
    match unit {
        AngleUnit::Gon => format!("{:.5}g", norm(az).to_degrees() / 0.9),
        _ => crate::format::format_bearing(norm(az)),
    }
}

/// Arc seconds as radians.
pub fn seconds(s: f64) -> f64 {
    (s / 3600.0).to_radians()
}
