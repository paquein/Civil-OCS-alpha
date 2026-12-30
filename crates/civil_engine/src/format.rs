// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil text formats shared with the plugin and the editor window.

/// Degrees as `d°mm'ss.s"`.
pub fn format_dms(deg: f64) -> String {
    let tenths = (deg.abs() * 36_000.0).round() as u64; // tenths of a second
    let (d, rest) = (tenths / 36_000, tenths % 36_000);
    format!("{}{d}°{:02}'{:04.1}\"", if deg < 0.0 && tenths > 0 { "-" } else { "" }, rest / 600, (rest % 600) as f64 / 10.0)
}

/// Azimuth (radians, from north, clockwise) as a quadrant bearing,
/// e.g. `N 45°30'00.0" E`.
pub fn format_bearing(az: f64) -> String {
    let deg = az.to_degrees().rem_euclid(360.0);
    let (ns, ew, angle) = match deg {
        d if d <= 90.0 => ("N", "E", d),
        d if d <= 180.0 => ("S", "E", 180.0 - d),
        d if d <= 270.0 => ("S", "W", d - 180.0),
        d => ("N", "W", 360.0 - d),
    };
    format!("{ns} {} {ew}", format_dms(angle))
}

/// `n` things, in words: `1 file`, `3 files`, `0 files`, never `3 file(s)`.
/// The plural is the word's own ([`plural_of`]): `1 entity`, `3 entities`,
/// `2 vertices`. [`one_or`] gives a word or a verb with no count before it.
/// `n` is any whole-number count (`usize`, `u32`, …). The plugin's command
/// messages count the same way (its `plural` is this one).
pub fn plural<N: Copy + PartialEq + From<u8> + std::fmt::Display>(n: N, what: &str) -> String {
    if n == N::from(1) {
        format!("{n} {what}")
    } else {
        format!("{n} {}", plural_of(what))
    }
}

/// The plural of `what`, by its last word: `entity` → `entities` (a
/// consonant before the `y`; `key` → `keys`), `fix` → `fixes`, `mesh` →
/// `meshes`, `vertex` → `vertices`, and an added `s` for the rest (hunt 3:
/// `plural` only added the `s`, so 33 lines could read `1 entities` by
/// writing the plural out). `plan entity` → `plan entities`.
pub fn plural_of(what: &str) -> String {
    let lower = what.to_ascii_lowercase();
    let ends = |tail: &str| lower.ends_with(tail);
    let cut = |n: usize, tail: &str| format!("{}{tail}", &what[..what.len() - n]);
    if ends("vertex") || ends("index") || ends("matrix") {
        cut(2, "ices")
    } else if ends("y") && !["ay", "ey", "oy", "uy"].iter().any(|t| ends(t)) && what.len() > 1 {
        cut(1, "ies")
    } else if ["s", "x", "z", "ch", "sh"].iter().any(|t| ends(t)) {
        cut(0, "es")
    } else {
        cut(0, "s")
    }
}

/// The word for `n` things where the plural is not an added `s` or the
/// count is not right before it, and the verb that agrees with it:
/// `one_or(n, "assembly", "assemblies")`, `one_or(n, "is", "are")`.
pub fn one_or<'a, N: PartialEq + From<u8>>(n: N, single: &'a str, many: &'a str) -> &'a str {
    if n == N::from(1) {
        single
    } else {
        many
    }
}

/// How a time is shown: `2026-11-02 18:04:51`.
const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// A stored time (RFC 3339 UTC, `2026-11-02T23:04:51Z`, as the version
/// history and the deleted folders keep it) in the machine's local time,
/// the one way every save time is shown: the editor's Restore list, the
/// command line's `RD_RESTORE LIST` and the restore dialogs (hunt 5,
/// answer 2: OCS showed UTC). A time that cannot be read is shown as
/// stored. The files keep UTC.
pub fn local_time(time: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(time) {
        Ok(t) => t.with_timezone(&chrono::Local).format(TIME_FORMAT).to_string(),
        Err(_) => time.to_owned(),
    }
}

/// [`local_time`] at a fixed offset east of UTC, in seconds: for tests
/// that must not depend on the machine's time zone.
pub fn time_at(time: &str, east_secs: i32) -> String {
    match (chrono::DateTime::parse_from_rfc3339(time), chrono::FixedOffset::east_opt(east_secs)) {
        (Ok(t), Some(offset)) => t.with_timezone(&offset).format(TIME_FORMAT).to_string(),
        _ => time.to_owned(),
    }
}

/// Metric station text: 1234.5 → "1+234.50" with 2 decimals (the
/// `0+000` layout; see [`StationFormat`] for the others).
pub fn format_station(s: f64, decimals: usize) -> String {
    StationFormat { left_digits: 1, plus_digits: Some(3), decimals: decimals as u8 }.format(s)
}

/// The decimals every station is shown with outside the drawing's own
/// station format: `0+098.05`, in messages, panels, reports and the
/// editor windows alike (hunt 5, answer 2; they mixed 2 and 3).
pub const STATION_DECIMALS: usize = 2;

/// A station the user typed, shown back with the precision typed: the
/// usual [`STATION_DECIMALS`], or more when more were typed (`1+300.125`
/// stays `1+300.125`, `1300` reads `1+300.00`).
pub fn station_as_typed(s: f64, typed: &str) -> String {
    let typed_decimals = typed.trim().rsplit_once('.').map_or(0, |(_, f)| f.chars().take_while(char::is_ascii_digit).count());
    format_station(s, typed_decimals.max(STATION_DECIMALS))
}

/// How a station is written, as a pattern the way users write one:
/// `0+000.00` (the default), `0+000`, `0+000.000`, `00+00.00` (100-unit
/// stations) or `0000.00` / `0.00` (a plain number, no plus). The digits
/// after `+` are the width of the part right of the plus (3 = the plus
/// every 1000, 2 = every 100), the digits after `.` are the decimals, and
/// no `+` is a plain number. Written to JSON as the pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StationFormat {
    /// Digits left of the plus (or of the whole number) as the pattern
    /// was written: cosmetic, so the pattern reads back as typed.
    pub left_digits: u8,
    /// Digits right of the plus; `None` for a plain number.
    pub plus_digits: Option<u8>,
    pub decimals: u8,
}

impl Default for StationFormat {
    /// `0+000.00`.
    fn default() -> Self {
        Self { left_digits: 1, plus_digits: Some(3), decimals: 2 }
    }
}

impl StationFormat {
    /// The patterns [`StationFormat::parse`] names in its refusals.
    pub const EXAMPLES: &'static str = "0+000.00, 0+000.0, 0+000, 0+000.000, 00+00.00, 0000.00, 0.00";
    const MAX_PLUS: u8 = 6;
    const MAX_DECIMALS: u8 = 6;

    /// A pattern as the user writes it (case and spaces don't matter).
    pub fn parse(pattern: &str) -> Result<Self, String> {
        let p: String = pattern.chars().filter(|c| !c.is_whitespace()).collect();
        let bad = || format!("'{pattern}' is not a station format. Write it like {} (digits after + are the width right of the plus, digits after . the decimals, no + for a plain number).", Self::EXAMPLES);
        let (whole, frac) = match p.split_once('.') {
            Some((w, f)) => (w, Some(f)),
            None => (p.as_str(), None),
        };
        let (left, right) = match whole.split_once('+') {
            Some((l, r)) => (l, Some(r)),
            None => (whole, None),
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(left) || left.len() > usize::from(Self::MAX_PLUS) {
            return Err(bad());
        }
        let left_digits = left.len() as u8;
        let plus_digits = match right {
            Some(r) => {
                if !digits(r) || r.len() > usize::from(Self::MAX_PLUS) {
                    return Err(bad());
                }
                Some(r.len() as u8)
            }
            None => None,
        };
        let decimals = match frac {
            Some(f) => {
                if !digits(f) || f.len() > usize::from(Self::MAX_DECIMALS) {
                    return Err(bad());
                }
                f.len() as u8
            }
            None => 0,
        };
        Ok(Self { left_digits, plus_digits, decimals })
    }

    /// The pattern this format is written as: `0+000.00`.
    pub fn pattern(&self) -> String {
        let mut s = "0".repeat(usize::from(self.left_digits.max(1)));
        if let Some(n) = self.plus_digits {
            s.push('+');
            s.push_str(&"0".repeat(usize::from(n)));
        }
        if self.decimals > 0 {
            s.push('.');
            s.push_str(&"0".repeat(usize::from(self.decimals)));
        }
        s
    }

    /// This layout with `decimals` decimals (a tick label at a whole
    /// station shows none).
    pub fn with_decimals(self, decimals: u8) -> Self {
        Self { decimals, ..self }
    }

    /// `s` written in this format, rounded to its decimals, the carry
    /// going through the plus (999.995 → `1+000.00`). A negative station
    /// keeps its sign in front: `-0+012.50`, `-12.50`.
    pub fn format(&self, s: f64) -> String {
        let scale = 10i64.pow(u32::from(self.decimals));
        let units = (s.abs() * scale as f64).round() as i64;
        let sign = if s < 0.0 && units != 0 { "-" } else { "" };
        let frac = |rest: i64| if self.decimals == 0 { String::new() } else { format!(".{:0w$}", rest, w = usize::from(self.decimals)) };
        match self.plus_digits {
            None => format!("{sign}{}{}", units / scale, frac(units % scale)),
            Some(n) => {
                let block = 10i64.pow(u32::from(n)) * scale;
                let (km, rest) = (units / block, units % block);
                format!("{sign}{km}+{:0w$}{}", rest / scale, frac(rest % scale), w = usize::from(n))
            }
        }
    }
}

impl std::fmt::Display for StationFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.pattern())
    }
}

impl std::str::FromStr for StationFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::parse(s)
    }
}

impl serde::Serialize for StationFormat {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.pattern())
    }
}

impl<'de> serde::Deserialize<'de> for StationFormat {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_bearing, format_dms, format_station, one_or, plural, time_at, StationFormat};

    /// A typed station is shown back with what was typed, never fewer
    /// than the usual 2 decimals.
    #[test]
    fn a_typed_station_keeps_its_decimals() {
        assert_eq!(super::station_as_typed(1300.125, "1+300.125"), "1+300.125");
        assert_eq!(super::station_as_typed(1300.0, "1300"), "1+300.00");
        assert_eq!(super::station_as_typed(98.054, "98.054"), "0+098.054");
        assert_eq!(super::station_as_typed(98.05, "0+098.05"), "0+098.05");
    }

    /// A stored UTC time is shown at the local offset, as date and time;
    /// a time that cannot be read is shown as stored.
    #[test]
    fn save_times_show_in_local_time() {
        assert_eq!(time_at("2026-11-02T23:04:51Z", 0), "2026-11-02 23:04:51");
        assert_eq!(time_at("2026-11-02T23:04:51Z", -6 * 3600), "2026-11-02 17:04:51");
        assert_eq!(time_at("2026-11-02T23:04:51Z", 2 * 3600), "2026-11-03 01:04:51");
        assert_eq!(time_at("yesterday", 0), "yesterday");
        assert!(!super::local_time("2026-11-02T23:04:51Z").contains(['T', 'Z']));
    }

    #[test]
    fn plural_counts_in_words() {
        assert_eq!(plural(1, "file"), "1 file");
        assert_eq!(plural(0, "file"), "0 files");
        assert_eq!(plural(24usize, "code warning"), "24 code warnings");
        assert_eq!(plural(1u32, "curve"), "1 curve");
        // The word's own plural, not an added `s` (hunt 3: `1 entities`).
        assert_eq!([plural(1, "entity"), plural(2, "entity"), plural(0, "plan entity")], ["1 entity", "2 entities", "0 plan entities"]);
        assert_eq!([plural(1, "vertex"), plural(3, "vertex"), plural(2, "fix"), plural(2, "boundary")], ["1 vertex", "3 vertices", "2 fixes", "2 boundaries"]);
        assert_eq!([plural(2, "key"), plural(2, "mesh"), plural(2, "branch"), plural(2, "class"), plural(2, "PVI")], ["2 keys", "2 meshes", "2 branches", "2 classes", "2 PVIs"]);
        assert_eq!(format!("{} {}", 2, one_or(2, "subassembly", "subassemblies")), "2 subassemblies");
        assert_eq!(format!("{} {} not balanced", plural(1, "curve"), one_or(1, "is", "are")), "1 curve is not balanced");
    }

    #[test]
    fn stations() {
        assert_eq!(format_station(1234.5, 2), "1+234.50");
        assert_eq!(format_station(1200.0, 0), "1+200");
        assert_eq!(format_station(999.9996, 3), "1+000.000");
        assert_eq!(format_station(-50.0, 0), "-0+050");
        assert_eq!(format_station(-0.0001, 2), "0+000.00");
    }

    /// Every documented pattern parses, writes itself back, and lays a
    /// station out as it says; the carry goes through the plus.
    #[test]
    fn station_format_patterns() {
        let f = |p: &str| StationFormat::parse(p).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(StationFormat::default(), f("0+000.00"));
        assert_eq!(f("0+000.00").format(1234.5), "1+234.50");
        assert_eq!(f("0+000.0").format(1234.56), "1+234.6");
        assert_eq!(f("0+000").format(1234.5), "1+235");
        assert_eq!(f("0+000.000").format(1234.5), "1+234.500");
        assert_eq!(f("00+00.00").format(1234.5), "12+34.50");
        assert_eq!(f("00+00.00").format(50.0), "0+50.00");
        assert_eq!(f("0000.00").format(1234.5), "1234.50");
        assert_eq!(f("0.00").format(1234.5), "1234.50");
        assert_eq!(f("0").format(1234.5), "1235");
        assert_eq!(f("0+0.0").format(1234.56), "123+4.6");
        // The rounding carry crosses the plus.
        assert_eq!(f("0+000.00").format(999.995), "1+000.00");
        assert_eq!(f("0+000").format(999.5), "1+000");
        assert_eq!(f("00+00.00").format(99.999), "1+00.00");
        // Negatives keep a sign in front, and a hair below zero is zero.
        assert_eq!(f("0+000.00").format(-12.5), "-0+012.50");
        assert_eq!(f("00+00.00").format(-12.5), "-0+12.50");
        assert_eq!(f("0.00").format(-12.5), "-12.50");
        assert_eq!(f("0+000.00").format(-0.0001), "0+000.00");
        // The pattern writes itself back, whatever the left part was.
        for p in ["0+000.00", "0+000.0", "0+000", "0+000.000", "00+00.00", "0000.00", "0.00", "0", "000+000"] {
            assert_eq!(f(p).pattern(), p);
            assert_eq!(f(p).to_string(), p);
        }
        assert_eq!(f("0000.00").format(12.5), "12.50");
        assert_eq!(f(" 0 + 000 . 00 ").pattern(), "0+000.00");
        assert_eq!(f("0+000.00").with_decimals(0).format(1234.5), "1+235");
        assert_eq!(f("0+000.00").with_decimals(0).pattern(), "0+000");
    }

    /// Anything else is refused with the examples.
    #[test]
    fn station_format_refusals() {
        for bad in ["", "+", "0+", "+000", "0+000.", "0+000.00.0", "0+000+00", "a+000", "0+00a", "0+0000000", "0+000.0000000", "1.000,00", "0+000 m", "-0+000"] {
            let e = StationFormat::parse(bad).unwrap_err();
            assert!(e.contains(StationFormat::EXAMPLES), "{bad}: {e}");
        }
    }

    /// Written as the pattern; an old file without it reads as the default.
    #[test]
    fn station_format_serde() {
        #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Debug)]
        struct Set {
            #[serde(default)]
            station_format: StationFormat,
        }
        let s = Set { station_format: StationFormat::parse("00+00.00").unwrap() };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"station_format":"00+00.00"}"#);
        assert_eq!(serde_json::from_str::<Set>(r#"{"station_format":"00+00.00"}"#).unwrap(), s);
        assert_eq!(serde_json::from_str::<Set>("{}").unwrap(), Set::default());
        assert!(serde_json::from_str::<Set>(r#"{"station_format":"nope"}"#).is_err());
    }

    #[test]
    fn degrees_minutes_and_seconds() {
        assert_eq!(format_dms(45.5), "45°30'00.0\"");
        assert_eq!(format_dms(0.0), "0°00'00.0\"");
        assert_eq!(format_dms(-12.25), "-12°15'00.0\"");
        // A hair below zero is zero, not "-0°".
        assert_eq!(format_dms(-1e-9), "0°00'00.0\"");
        // Rounded to the nearest tenth of a second, not truncated.
        assert_eq!(format_dms(10.999_999_99), "11°00'00.0\"");
    }

    #[test]
    fn azimuths_as_quadrant_bearings() {
        assert_eq!(format_bearing(0.0), "N 0°00'00.0\" E");
        assert_eq!(format_bearing(std::f64::consts::FRAC_PI_2), "N 90°00'00.0\" E");
        assert_eq!(format_bearing(std::f64::consts::PI), "S 0°00'00.0\" E");
        assert_eq!(format_bearing(3.0 * std::f64::consts::FRAC_PI_2), "S 90°00'00.0\" W");
        // North again, from the other side of the circle.
        assert_eq!(format_bearing(2.0 * std::f64::consts::PI), "N 0°00'00.0\" E");
    }
}
