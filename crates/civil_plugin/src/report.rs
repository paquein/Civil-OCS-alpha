//! Alignment reports as CSV, after Civil 3D's alignment reports: PI
//! stations, geometry elements, and stations at a spacing.

use civil_engine::alignment::build::to_pis_with_stations;
use civil_engine::alignment::{Alignment, Element, Increments, Rotation, Side};

use civil_engine::alignment::design::{CheckFailure, CheckKind};
use civil_engine::superelevation::{max_relative_gradient, min_radius, CurveSuper, SuperelevationSettings};

use crate::draw::format_station;

/// Azimuths and angles use the engine's shared text formats, so the reports,
/// the tables and the editor's labels all read the same.
pub use civil_engine::format::{format_bearing as bearing, format_dms as dms};

pub(crate) fn f3(v: f64) -> String {
    let s = format!("{:.3}", v + 0.0);
    // A hair below zero rounds to "-0.000"; a report reads "0.000".
    if s == "-0.000" { "0.000".into() } else { s }
}

/// Travel direction at a station: the left normal turned 90° clockwise.
fn direction_at(a: &Alignment, sta: f64) -> Option<f64> {
    let (_, left) = a.orthogonal_at_station(sta, Side::Left).ok()?;
    Some(left.e.atan2(left.n) + std::f64::consts::FRAC_PI_2)
}

fn end_station(a: &Alignment, e: &Element) -> f64 {
    a.internal_to_station(a.station_to_internal(e.sta_start()) + e.length())
}

/// PI station report: each PI with station, coordinates, deflection,
/// radius and spirals. `None` when the alignment has no PI form.
pub fn pi_report(a: &Alignment) -> Option<String> {
    let pis = to_pis_with_stations(a).ok()?;
    let mut s = String::from("PI,Station,Northing,Easting,Deflection,Side,Radius,SpiralIn,SpiralOut,BearingAhead,DistanceAhead\n");
    for (i, (p, sta)) in pis.iter().enumerate() {
        let next = pis.get(i + 1).map(|(n, _)| n.point);
        let prev = i.checked_sub(1).map(|k| pis[k].0.point);
        let (defl, side) = match (prev, next) {
            (Some(b), Some(n)) => {
                let d = (b.angle_to(p.point) - p.point.angle_to(n) + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                // In the (N, E) frame turning clockwise lowers the angle above: a right turn.
                (dms(d.abs().to_degrees()), if d.abs() < 1e-12 { "" } else if d < 0.0 { "Right" } else { "Left" })
            }
            _ => (String::new(), ""),
        };
        let r = p.radius.map(f3).unwrap_or_default();
        let len = |v: f64| if p.radius.is_some() && v > 0.0 { f3(v) } else { String::new() };
        let (brg, dist) = next.map(|n| (bearing(p.point.angle_to(n)), f3(p.point.distance(n)))).unwrap_or_default();
        s += &format!(
            "{},{},{},{},{defl},{side},{r},{},{},{brg},{dist}\n",
            i + 1,
            format_station(*sta, 3),
            f3(p.point.n),
            f3(p.point.e),
            len(p.spiral_in),
            len(p.spiral_out)
        );
    }
    Some(s)
}

/// Geometry element report: one row per line, curve and spiral.
pub fn element_report(a: &Alignment) -> String {
    let mut s = String::from(
        "No,Type,StartStation,EndStation,Length,BearingStart,BearingEnd,Rotation,Radius,RadiusStart,RadiusEnd,Delta,Tangent,Chord,MidOrdinate,External,A,Theta,X,Y,LongTangent,ShortTangent\n",
    );
    for (i, e) in a.elements.iter().enumerate() {
        let (s0, s1) = (e.sta_start(), end_station(a, e));
        let rot = |r: Rotation| if r == Rotation::Cw { "Right" } else { "Left" };
        let head = format!("{},{},{},{},{}", i + 1, e.type_name(), format_station(s0, 3), format_station(s1, 3), f3(e.length()));
        let row = match e {
            Element::Line(l) => format!("{head},{b},{b},,,,,,,,,,,,,,,", b = bearing(l.direction)),
            Element::Curve(c) => format!(
                "{head},{},{},{},{},,,{},{},{},{},{},,,,,,",
                bearing(c.dir_start),
                bearing(c.dir_end),
                rot(c.rotation),
                f3(c.radius),
                dms(c.delta.abs().to_degrees()),
                f3(c.tangent),
                f3(c.chord),
                f3(c.mid_ord),
                f3(c.external)
            ),
            Element::Spiral(sp) => {
                let r = |v: f64| if v.is_finite() { f3(v) } else { "INF".into() };
                format!(
                    "{head},{},{},{},,{},{},,,{},,,{},{},{},{},{},{}",
                    bearing(sp.dir_start),
                    bearing(sp.dir_end),
                    rot(sp.rotation),
                    r(sp.radius_start),
                    r(sp.radius_end),
                    f3(sp.chord),
                    f3(sp.constant),
                    dms(sp.theta.abs().to_degrees()),
                    f3(sp.total_x),
                    f3(sp.total_y),
                    f3(sp.tan_long),
                    f3(sp.tan_short)
                )
            }
        };
        s += &row;
        s += "\n";
    }
    s
}

/// Stations every `step` metres plus the geometry points, with
/// coordinates and bearing.
pub fn station_report(a: &Alignment, step: f64) -> Result<String, String> {
    let stations = a.generate_stations(None, None, Increments::all(step), true).map_err(|e| e.to_string())?;
    let mut s = String::from("Station,Northing,Easting,Bearing,Azimuth\n");
    for sta in stations {
        let Ok(p) = a.point_at_station(sta) else { continue };
        let az = direction_at(a, sta).unwrap_or(0.0);
        s += &format!(
            "{},{},{},{},{:.6}\n",
            format_station(sta, 3),
            f3(p.n),
            f3(p.e),
            bearing(az),
            az.to_degrees().rem_euclid(360.0)
        );
    }
    Ok(s)
}

/// One line for a failed design check, e.g. "Curve 2 at 1+120.000: radius
/// 200.000 m < 251.97 m minimum at 80 km/h".
pub fn check_message(a: &Alignment, f: &CheckFailure) -> String {
    let what = a.elements.get(f.element).map_or("Element", Element::type_name);
    let head = format!("{what} {} at {}", f.element + 1, format_station(f.station, 2));
    match f.kind {
        CheckKind::CurveRadius => format!("{head}: radius {:.3} m < {:.2} m minimum at {} km/h", f.value, f.required, f.speed),
        CheckKind::SpiralLength => format!("{head}: length {:.3} m < {:.2} m minimum at {} km/h", f.value, f.required, f.speed),
        CheckKind::BrokenBackTangent => {
            format!("{head}: tangent between curves turning the same way {:.3} m < {:.2} m (15 s at {} km/h)", f.value, f.required, f.speed)
        }
    }
}

fn check_name(k: CheckKind) -> &'static str {
    match k {
        CheckKind::CurveRadius => "Minimum radius",
        CheckKind::SpiralLength => "Minimum spiral length",
        CheckKind::BrokenBackTangent => "Broken-back tangent",
    }
}

/// The "Design checks" block of the elements report: one row per failed
/// check, or a line saying there are none (or no design speeds).
pub fn design_check_block(a: &Alignment, failures: &[CheckFailure], e_max: f64) -> String {
    let mut s = format!("\nDesign checks (AASHTO 2011 metric, e max {e_max}%)\nNo,Type,Station,Check,Value,Required,Speed\n");
    if a.design_speeds.is_empty() {
        s += &crate::commands::name_the_buttons("No design speeds (RD_ALIGNSPEED)\n");
    } else if failures.is_empty() {
        s += "No design check failures\n";
    }
    for f in failures {
        let what = a.elements.get(f.element).map_or("", Element::type_name);
        s += &format!("{},{what},{},{},{},{},{}\n", f.element + 1, format_station(f.station, 3), check_name(f.kind), f3(f.value), f3(f.required), f.speed);
    }
    s
}

/// One profile design check failure, for the command line.
pub fn profile_check_message(f: &civil_engine::profile_design::ProfileCheckFailure) -> String {
    use civil_engine::profile_design::ProfileCheckKind as K;
    let head = format!("PVI {} at {}", f.pvi + 1, format_station(f.station, 2));
    let at = f.speed.map(|v| format!(" at {v} km/h")).unwrap_or_default();
    match f.kind {
        K::CrestK => format!("{head}: crest K {:.1} < {:.1}{at}", f.value, f.required),
        K::SagK => format!("{head}: sag K {:.1} < {:.1}{at}", f.value, f.required),
        K::CurveLength => format!("{head}: curve length {:.3} m < {:.1} m{at}", f.value, f.required),
        K::NoCurve => format!("{head}: no vertical curve on a {:.2}% grade change{at}", f.value),
        K::MaxGrade => format!("{head}: grade {:.2}% > {}% maximum to the next PVI", f.value, f.required),
    }
}

fn profile_check_name(k: civil_engine::profile_design::ProfileCheckKind) -> &'static str {
    use civil_engine::profile_design::ProfileCheckKind as K;
    match k {
        K::CrestK => "Crest K",
        K::SagK => "Sag K",
        K::CurveLength => "Minimum curve length",
        K::NoCurve => "No vertical curve",
        K::MaxGrade => "Maximum grade",
    }
}

/// The "Design checks" block of the PVI report: one row per failure, or a
/// line saying there are none (or no design speeds).
pub fn profile_check_block(a: &Alignment, failures: &[civil_engine::profile_design::ProfileCheckFailure], max_grade: Option<f64>) -> String {
    let mg = max_grade.map(|m| format!(", max grade {m}%")).unwrap_or_default();
    let mut s = format!("\nDesign checks (AASHTO 2011 metric{mg})\nPVI,Station,Check,Value,Required,Speed\n");
    if a.design_speeds.is_empty() {
        s += &crate::commands::name_the_buttons("No design speeds (RD_ALIGNSPEED): curves not checked\n");
    }
    if failures.is_empty() && (!a.design_speeds.is_empty() || max_grade.is_some()) {
        s += "No design check failures\n";
    }
    for f in failures {
        s += &format!(
            "{},{},{},{},{},{}\n",
            f.pvi + 1,
            format_station(f.station, 3),
            profile_check_name(f.kind),
            f3(f.value),
            f3(f.required),
            f.speed.map(|v| v.to_string()).unwrap_or_default()
        );
    }
    s
}

/// Superelevation report (Civil 3D's superelevation critical stations): the
/// settings, then one row per curve with its critical stations as displayed
/// stations, then the warnings.
pub fn super_report(a: &Alignment, s: &SuperelevationSettings, curves: &[CurveSuper], warnings: &[String]) -> String {
    let mut out = String::from("DesignSpeed,EMax,NormalCrown,LaneWidth,LanesRotated,RunoffOnTangent,Pivot,MaxRelativeGradient,MinRadius\n");
    out += &format!(
        "{},{},{},{},{},{:.4},{:?},{},{}\n\n",
        s.design_speed_kmh,
        s.e_max,
        s.normal_crown,
        s.lane_width,
        s.lanes_rotated,
        s.runoff_on_tangent,
        s.rotation,
        max_relative_gradient(s.design_speed_kmh),
        f3(min_radius(s))
    );
    out += "Curve,Start,End,Side,Radius,E,BeginNormalCrown,LevelCrown,ReverseCrown,BeginFullSuper,EndFullSuper,ReverseCrownOut,LevelCrownOut,EndNormalCrown\n";
    let st = |x: f64| format_station(a.internal_to_station(x), 3);
    for (i, c) in curves.iter().enumerate() {
        let side = if c.side == Side::Right { "Right" } else { "Left" };
        let mark = |k: usize| if c.overridden[k] { "*" } else { "" };
        out += &format!("{},{},{},{side},{},{}{}", i + 1, st(c.start), st(c.end), f3(c.radius), f3(c.e_design), mark(8));
        for (k, x) in c.stations().into_iter().enumerate() {
            out += ",";
            out += &st(x);
            out += mark(k);
        }
        out += "\n";
    }
    if curves.iter().any(|c| c.overridden.iter().any(|o| *o)) {
        out += &crate::commands::name_the_buttons("\n\"* hand override (RD_SUPEREDIT)\"\n");
    }
    if !warnings.is_empty() {
        out += "\nWarning\n";
        for w in warnings {
            out += &format!("\"{}\"\n", w.replace('"', "\"\""));
        }
    }
    out
}

/// Civil 3D's alignment inquiry: the parameters of element `i` (0-based)
/// as (label, value), stations displayed, angles in d°mm'ss.s", and the
/// deflection to the next element.
pub fn element_info(a: &Alignment, i: usize) -> Option<Vec<(&'static str, String)>> {
    let e = a.elements.get(i)?;
    let s0 = a.station_to_internal(e.sta_start());
    let pt = |p: civil_engine::Point| format!("N {} E {}", f3(p.n), f3(p.e));
    let mut out = vec![
        ("Element", format!("{} ({} of {})", e.type_name(), i + 1, a.elements.len())),
        ("Start station", format_station(e.sta_start(), 2)),
        ("End station", format_station(a.internal_to_station(s0 + e.length()), 2)),
        ("Start", pt(e.start())),
        ("End", pt(e.end())),
        ("Length", f3(e.length())),
    ];
    let side = |r: Rotation| if r == Rotation::Cw { "right" } else { "left" };
    let (dir_in, dir_out) = match e {
        Element::Line(l) => {
            out.push(("Direction", bearing(l.direction)));
            (l.direction, l.direction)
        }
        Element::Curve(c) => {
            out.extend([
                ("Radius", format!("{} {}", f3(c.radius), side(c.rotation))),
                ("Delta", dms(c.delta.to_degrees())),
                ("Tangent", f3(c.tangent)),
                ("Chord", f3(c.chord)),
                ("Chord direction", bearing(c.start.angle_to(c.end))),
                ("External", f3(c.external)),
                ("Mid-ordinate", f3(c.mid_ord)),
                ("Centre", pt(c.center)),
            ]);
            (c.dir_start, c.dir_end)
        }
        Element::Spiral(sp) => {
            let r = |x: f64| if x.is_finite() { f3(x) } else { "∞".into() };
            out.extend([
                ("Type", sp.spi_type.clone()),
                ("A", f3(sp.constant)),
                ("Radius in", r(sp.radius_start)),
                ("Radius out", r(sp.radius_end)),
                ("Turn", format!("{} {}", dms(sp.theta.to_degrees()), side(sp.rotation))),
                ("X (local)", f3(sp.total_x)),
                ("Y (local)", f3(sp.total_y)),
                ("Long tangent", f3(sp.tan_long)),
                ("Short tangent", f3(sp.tan_short)),
            ]);
            (sp.dir_start, sp.dir_end)
        }
    };
    if !matches!(e, Element::Line(_)) {
        out.push(("Direction in", bearing(dir_in)));
        out.push(("Direction out", bearing(dir_out)));
    }
    if let Some(n) = a.elements.get(i + 1) {
        let next_in = match n {
            Element::Line(l) => l.direction,
            Element::Curve(c) => c.dir_start,
            Element::Spiral(sp) => sp.dir_start,
        };
        let d = (next_in - dir_out + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let text = if d.abs() < 1e-9 {
            "0°00'00.0\" (tangent)".to_owned()
        } else {
            format!("{} {}", dms(d.abs().to_degrees()), if d > 0.0 { "right" } else { "left" })
        };
        out.push(("Deflection to next", text));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::Point;

    #[test]
    fn inquiry_of_a_curve_and_a_clothoid() {
        // The sample R 200 curve: tangent at 30°, 40° right (Δ/2 = 20°).
        let p0 = Point::new(0.0, 0.0);
        let p1 = p0.polar(30f64.to_radians(), 300.0);
        let p2 = p1.polar(70f64.to_radians(), 300.0);
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&[Pi::new(p0, None), Pi::new(p1, Some(200.0)), Pi::new(p2, None)]).unwrap(), ..Default::default() }).unwrap();
        let get = |rows: &[(&str, String)], k: &str| rows.iter().find(|r| r.0 == k).unwrap_or_else(|| panic!("no {k} in {rows:?}")).1.clone();
        let c = element_info(&a, 1).unwrap();
        assert_eq!(get(&c, "Element"), "Curve (2 of 3)");
        assert_eq!(get(&c, "Radius"), "200.000 right");
        assert_eq!(get(&c, "Delta"), "40°00'00.0\"");
        assert_eq!(get(&c, "Tangent"), "72.794");
        assert_eq!(get(&c, "Chord"), "136.808");
        assert_eq!(get(&c, "External"), "12.836");
        // R (1 − cos 20°) = 12.0615.
        assert_eq!(get(&c, "Mid-ordinate"), "12.061");
        assert_eq!(get(&c, "Chord direction"), "N 50°00'00.0\" E");
        assert_eq!(get(&c, "Start station"), "1+227.21");
        assert_eq!(get(&c, "Deflection to next"), "0°00'00.0\" (tangent)");
        // The first line: its direction, and the angle into the curve (tangent).
        let l = element_info(&a, 0).unwrap();
        assert_eq!(get(&l, "Direction"), "N 30°00'00.0\" E");
        assert_eq!(get(&l, "Length"), "227.206");
        assert!(element_info(&a, 2).unwrap().iter().all(|r| r.0 != "Deflection to next"));
        assert!(element_info(&a, 3).is_none());
        // Angle points without curves: the deflection is the turn.
        let b = Alignment::new(&AlignmentData { coord_geom: from_pis(&[Pi::new(p0, None), Pi::new(p1, None), Pi::new(p2, None)]).unwrap(), ..Default::default() }).unwrap();
        assert_eq!(get(&element_info(&b, 0).unwrap(), "Deflection to next"), "40°00'00.0\" right");

        // Clothoid in, R 200, Ls 50: A = 100, turn L/2R = 0.125 rad, X ≈ 49.922, Y ≈ 2.081.
        let sp = Alignment::new(&AlignmentData {
            coord_geom: from_pis(&[Pi::new(p0, None), Pi { point: p1, radius: Some(200.0), spiral_in: 50.0, spiral_out: 50.0, ..Default::default() }, Pi::new(p2, None)]).unwrap(),
            ..Default::default()
        })
        .unwrap();
        let s = element_info(&sp, 1).unwrap();
        assert_eq!(get(&s, "Element"), "Spiral (2 of 5)");
        assert_eq!(get(&s, "A"), "100.000");
        assert_eq!(get(&s, "Radius in"), "∞");
        assert_eq!(get(&s, "Radius out"), "200.000");
        assert_eq!(get(&s, "Turn"), format!("{} right", dms(0.125f64.to_degrees())));
        assert_eq!(get(&s, "X (local)"), "49.922");
        assert_eq!(get(&s, "Y (local)"), "2.081");
    }

    #[test]
    fn bearings() {
        assert_eq!(bearing(0.0), "N 0°00'00.0\" E");
        assert_eq!(bearing(45.5f64.to_radians()), "N 45°30'00.0\" E");
        assert_eq!(bearing(135f64.to_radians()), "S 45°00'00.0\" E");
        assert_eq!(bearing(200f64.to_radians()), "S 20°00'00.0\" W");
        assert_eq!(bearing(-30f64.to_radians()), "N 30°00'00.0\" W");
        assert_eq!(dms(10.999_999_99), "11°00'00.0\"");
    }

    #[test]
    fn reports_for_a_spiral_curve() {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi { spiral_in: 40.0, spiral_out: 40.0, ..Pi::new(Point::new(500.0, 0.0), Some(200.0)) },
            Pi::new(Point::new(500.0, 500.0), None),
        ];
        let data = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let pi = pi_report(&a).unwrap();
        let rows: Vec<&str> = pi.lines().collect();
        assert_eq!(rows.len(), 4, "{pi}");
        // North then east: a 90° right turn at the PI, 500 m along.
        assert!(rows[2].starts_with("2,1+500.000,500.000,0.000,90°00'00.0\",Right,200.000,40.000,40.000,N 90°00'00.0\" E,500.000"), "{pi}");
        let el = element_report(&a);
        let kinds: Vec<&str> = el.lines().skip(1).map(|l| l.split(',').nth(1).unwrap()).collect();
        assert_eq!(kinds, ["Line", "Spiral", "Curve", "Spiral", "Line"]);
        assert!(el.lines().all(|l| l.split(',').count() == 22), "{el}");
        assert!(el.lines().nth(2).unwrap().contains(",Right,,INF,200.000,"), "{el}");
        let st = station_report(&a, 100.0).unwrap();
        assert!(st.lines().nth(1).unwrap().starts_with("1+000.000,0.000,0.000,N 0°00'00.0\" E,0.000000"), "{st}");
        assert!(st.lines().last().unwrap().contains("N 90°00'00.0\" E,90.000000"), "{st}");
    }

    #[test]
    fn superelevation_report() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let data = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let s = SuperelevationSettings::default();
        let (curves, warnings) = civil_engine::superelevation::calculate(&a, &s);
        let r = super_report(&a, &s, &curves, &warnings);
        let rows: Vec<&str> = r.lines().collect();
        assert_eq!(rows[1], "80,6,2,3.6,1,0.6667,CenterLine,0.5,251.969", "{r}");
        assert_eq!(rows[2], "");
        assert!(rows[3].starts_with("Curve,Start,End,Side,Radius,E,BeginNormalCrown,"), "{r}");
        assert_eq!(rows[3].split(',').count(), 14);
        // PC at 1+417.157 (500 − 200·tan 22.5°), displayed from the start station 1+000.
        assert_eq!(
            rows[4],
            "1,1+417.157,1+574.237,Right,200.000,6.000,1+373.957,1+388.357,1+402.757,1+431.557,1+559.837,1+588.637,1+603.037,1+617.437",
            "{r}"
        );
        // 200 m is under the minimum radius: one warning, quoted, with the displayed station.
        assert_eq!(&rows[5..], ["", "Warning", "\"curve at 1+417.16: radius 200.000 m is below the minimum 251.969 m for 80 km/h at e_max 6%\""], "{r}");
    }

    #[test]
    fn design_checks_block() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let speeds = vec![civil_engine::alignment::DesignSpeed { station: 1000.0, speed_kmh: 80.0 }];
        let data = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), design_speeds: speeds, ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let f = civil_engine::alignment::design::check(&a, 6.0);
        assert_eq!(check_message(&a, &f[0]), "Curve 2 at 1+417.16: radius 200.000 m < 251.97 m minimum at 80 km/h");
        let b = design_check_block(&a, &f, 6.0);
        let rows: Vec<&str> = b.lines().collect();
        assert_eq!(rows, ["", "Design checks (AASHTO 2011 metric, e max 6%)", "No,Type,Station,Check,Value,Required,Speed", "2,Curve,1+417.157,Minimum radius,200.000,251.969,80"]);
        let none = Alignment::new(&AlignmentData { design_speeds: vec![], ..data }).unwrap();
        assert!(design_check_block(&none, &[], 6.0).ends_with(&format!("No design speeds ({})\n", civil_ribbon::place_of_line("RD_ALIGNSPEED").unwrap().full_path())));
    }

    #[test]
    fn profile_checks_block_and_markers() {
        use civil_engine::profile::{Pvi, VCurve};
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 1000.0), None)];
        let speeds = vec![civil_engine::alignment::DesignSpeed { station: 1000.0, speed_kmh: 80.0 }];
        let data = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), design_speeds: speeds, ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        // Stations 1+000..2+000 (internal = displayed without equations). Crest +2/−2 with L 80 (K 20) at 1+250, then a 7% climb.
        let pvis = vec![
            Pvi::new(1000.0, 100.0),
            Pvi { curve: Some(VCurve::Parabola { length: Some(80.0), k: None }), ..Pvi::new(1250.0, 105.0) },
            Pvi::new(1500.0, 100.0),
            Pvi::new(2000.0, 135.0),
        ];
        let f = civil_engine::profile_design::check_profile(&a, &pvis, Some(6.0)).unwrap();
        let msgs: Vec<String> = f.iter().map(profile_check_message).collect();
        assert_eq!(
            msgs,
            [
                "PVI 2 at 1+250.00: crest K 20.0 < 26.0 at 80 km/h",
                "PVI 3 at 1+500.00: grade 7.00% > 6% maximum to the next PVI",
                "PVI 3 at 1+500.00: no vertical curve on a 9.00% grade change at 80 km/h",
            ]
        );
        let b = profile_check_block(&a, &f, Some(6.0));
        let rows: Vec<&str> = b.lines().collect();
        assert_eq!(&rows[..4], ["", "Design checks (AASHTO 2011 metric, max grade 6%)", "PVI,Station,Check,Value,Required,Speed", "2,1+250.000,Crest K,20.000,26.000,80"]);
        assert_eq!(rows[4], "3,1+500.000,Maximum grade,7.000,6.000,");
        let none = Alignment::new(&AlignmentData { design_speeds: vec![], ..data }).unwrap();
        assert!(profile_check_block(&none, &[], None).ends_with(&format!("No design speeds ({}): curves not checked\n", civil_ribbon::place_of_line("RD_ALIGNSPEED").unwrap().full_path())));
        assert!(profile_check_block(&a, &[], None).ends_with("No design check failures\n"));
        // Marker: on the profile at the PVI station, in view units.
        let v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        let pr = civil_engine::profile::ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Default::default(), pvis: pvis.clone(), gaps: vec![], offset_of: None, superimposed_of: None };
        let frame = crate::pview::Frame::new(&a, std::slice::from_ref(&pr), &v);
        let prof = pr.profile().unwrap();
        let m = crate::pview::check_marker(&v, &frame, &prof, &f[0], false, 2.0).unwrap();
        let (x, y) = frame.xy(&v, 1250.0, prof.elevation_at(1250.0).unwrap());
        assert!((m.triangle[1].0 + m.triangle[2].0 - 2.0 * x).abs() < 1e-9 && (m.triangle[2].0 - m.triangle[1].0 - 6.0).abs() < 1e-9);
        assert!(m.triangle[0].1 > y && m.triangle[1].1 < y && m.text_at.1 < m.triangle[1].1);
        assert_eq!(m.text, "K < 26.0");
        // At a sag the notes go above the triangle (the label stack goes down).
        let up = crate::pview::check_marker(&v, &frame, &prof, &f[0], true, 2.0).unwrap();
        assert!(up.above && up.text_at.1 > up.triangle[0].1);
        assert_eq!(crate::pview::check_note(&f[1]), "G > 6%");
        assert_eq!(crate::pview::check_note(&f[2]), "No VC");
        // Entities: a triangle and a note per failure on C-PROF-CHECK.
        let ents = crate::pview::check_markers(&v, &a, std::slice::from_ref(&pr), &[("FG".into(), f.clone())], 2.0);
        assert_eq!(ents.len(), 6);
        // Two failures at one PVI: one triangle, two notes.
        let two = vec![f[0].clone(), civil_engine::profile_design::ProfileCheckFailure { kind: civil_engine::profile_design::ProfileCheckKind::CurveLength, value: 80.0, required: 90.0, ..f[0].clone() }];
        let ents = crate::pview::check_markers(&v, &a, std::slice::from_ref(&pr), &[("FG".into(), two)], 2.0);
        assert_eq!(ents.iter().filter(|e| matches!(e, ocs_plugin_api::host::EntityType::LwPolyline(_))).count(), 1);
        assert_eq!(ents.len(), 3);
    }
}

/// Civil 3D's Station and Curve report: one row per element with all its
/// parameters (the alignment inquiry's), columns the union of them in the
/// order first seen, blank where an element has no such value.
pub fn station_curve_report(a: &Alignment) -> String {
    let rows: Vec<Vec<(&'static str, String)>> = (0..a.elements.len()).filter_map(|i| element_info(a, i)).collect();
    let mut cols: Vec<&'static str> = Vec::new();
    for r in &rows {
        for (k, _) in r {
            if !cols.contains(k) {
                cols.push(k);
            }
        }
    }
    let mut s = cols.iter().map(|c| crate::sview::csv_field(c)).collect::<Vec<_>>().join(",") + "\n";
    for r in &rows {
        let cells: Vec<String> = cols.iter().map(|c| r.iter().find(|(k, _)| k == c).map(|(_, v)| crate::sview::csv_field(v)).unwrap_or_default()).collect();
        s += &cells.join(",");
        s.push('\n');
    }
    s
}

/// The stations of a profile station report (internal stations): the
/// `steps` inside the profile, its PVIs, BVC/EVC and high/low points,
/// sorted, with what each is ("PVI 2", "BVC 2", "High 2"; joined with
/// "/" when two fall together, 1 mm apart or less).
pub fn profile_station_list(pvis: &[civil_engine::profile::Pvi], steps: &[f64]) -> Result<Vec<(f64, String)>, String> {
    let rows = civil_engine::profile::pvi_report(pvis).map_err(|e| e.to_string())?;
    let (lo, hi) = (pvis[0].station, pvis[pvis.len() - 1].station);
    let mut list: Vec<(f64, String)> = steps.iter().filter(|s| **s >= lo - 1e-6 && **s <= hi + 1e-6).map(|s| (*s, String::new())).collect();
    for (i, r) in rows.iter().enumerate() {
        list.push((r.station, format!("PVI {}", i + 1)));
        if let Some(c) = &r.curve {
            list.push((c.bvc.0, format!("BVC {}", i + 1)));
            list.push((c.evc.0, format!("EVC {}", i + 1)));
            if let Some((s, _)) = c.high_low {
                let crest = r.grade_out.unwrap_or(0.0) < r.grade_in.unwrap_or(0.0);
                list.push((s, format!("{} {}", if crest { "High" } else { "Low" }, i + 1)));
            }
        }
    }
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, String)> = Vec::new();
    for (s, what) in list {
        match out.last_mut() {
            Some(last) if (s - last.0).abs() <= 1e-3 => {
                if !what.is_empty() {
                    last.1 = if last.1.is_empty() { what } else { format!("{}/{what}", last.1) };
                }
            }
            _ => out.push((s, what)),
        }
    }
    Ok(out)
}

/// Cut or fill depth: design minus existing, positive = fill.
pub fn cut_fill(design: f64, existing: f64) -> f64 {
    design - existing
}

/// The profile station report: station, what is there, elevation and
/// grade, and with an existing-ground profile its elevation and the
/// cut/fill depth (FG − EG; positive = fill).
pub fn profile_stations_csv(list: &[(f64, String)], fg: &civil_engine::profile::Profile, eg: Option<&civil_engine::profile::Profile>, sta: &dyn Fn(f64) -> String) -> String {
    let mut s = String::from("Station,Point,Elevation,Grade%");
    if eg.is_some() {
        s += ",EG Elevation,Cut/Fill (+ fill)";
    }
    s.push('\n');
    for (st, what) in list {
        let (Some(z), Some(g)) = (fg.elevation_at(*st), fg.grade_at(*st)) else { continue };
        s += &format!("{},{what},{},{}", sta(*st), f3(z), f3(g * 100.0));
        if let Some(eg) = eg {
            match eg.elevation_at(*st) {
                Some(e) => s += &format!(",{},{}", f3(e), f3(cut_fill(z, e))),
                None => s += ",,",
            }
        }
        s.push('\n');
    }
    s
}

/// Civil 3D's Vertical Curve report: one row per curve of the profile.
pub fn vertical_curve_report(pvis: &[civil_engine::profile::Pvi], sta: &dyn Fn(f64) -> String) -> Result<String, String> {
    let rows = civil_engine::profile::pvi_report(pvis).map_err(|e| e.to_string())?;
    let mut s = String::from("PVI,PVI Station,PVI Elevation,Type,Curve,Grade In%,Grade Out%,A%,L,L In,L Out,K,BVC Station,BVC Elevation,EVC Station,EVC Elevation,High/Low Station,High/Low Elevation,Radius\n");
    for (i, r) in rows.iter().enumerate() {
        let Some(c) = &r.curve else { continue };
        let (g1, g2) = (r.grade_in.unwrap_or(0.0), r.grade_out.unwrap_or(0.0));
        let kind = if g2 < g1 { "Crest" } else { "Sag" };
        let k = if c.k.is_finite() { f3(c.k) } else { String::new() };
        let hl = c.high_low.map(|(st, z)| format!("{},{}", sta(st), f3(z))).unwrap_or_else(|| ",".into());
        s += &format!(
            "{},{},{},{kind},{},{},{},{},{},{},{},{k},{},{},{},{},{hl},{}\n",
            i + 1,
            sta(r.station),
            f3(r.elevation),
            c.kind,
            f3(g1 * 100.0),
            f3(g2 * 100.0),
            f3(((g2 - g1) * 100.0).abs()),
            f3(c.length),
            f3(c.lin),
            f3(c.lout),
            sta(c.bvc.0),
            f3(c.bvc.1),
            sta(c.evc.0),
            f3(c.evc.1),
            c.radius.map(f3).unwrap_or_default(),
        );
    }
    Ok(s)
}

/// One point of a stakeout report: where it is from the alignment.
pub struct Stake<'a> {
    pub point: &'a civil_engine::points::CogoPoint,
    /// Displayed station and offset (right +); `None` off the alignment.
    pub at: Option<(f64, f64)>,
}

/// Where each point is from the alignment. Beside an end exactly (as
/// `RD_POINTALIGN` places points there), rounding can put its foot a hair
/// outside, which `station_offset` (after Road) counts as off; within 1 µm
/// it takes the end's station here.
pub fn stakes<'a>(a: &Alignment, points: impl IntoIterator<Item = &'a civil_engine::points::CogoPoint>) -> Vec<Stake<'a>> {
    points.into_iter().map(|p| Stake { point: p, at: station_of(a, p.point()) }).collect()
}

/// Displayed station and offset (right +) of `p` from the alignment, as
/// the stakeout report finds them; `None` off it.
pub fn station_of(a: &Alignment, p: civil_engine::Point) -> Option<(f64, f64)> {
    a.station_offset(p).or_else(|| {
        [a.sta_start, a.built_sta_end()].into_iter().find_map(|sta| {
            let o = a.point_at_station(sta).ok()?;
            let az = direction_at(a, sta)?;
            let (dn, de) = (p.n - o.n, p.e - o.e);
            let along = dn * az.cos() + de * az.sin();
            (along.abs() <= 1e-6).then(|| (sta, -dn * az.sin() + de * az.cos()))
        })
    })
}

/// Civil 3D's stakeout report: per point its number, description,
/// coordinates, station and offset (right +), and with a profile its
/// elevation there and the cut/fill to the point (profile − point Z,
/// positive = fill). Points not beside the alignment come in a block at
/// the end.
pub fn stakeout_report(a: &Alignment, stakes: &[Stake], prof: Option<&civil_engine::profile::Profile>) -> String {
    let mut s = String::from("Point,Description,Northing,Easting,Elevation,Station,Offset");
    if prof.is_some() {
        s += ",Profile Elevation,Cut/Fill (+ fill)";
    }
    s.push('\n');
    let z = |p: &civil_engine::points::CogoPoint| p.elevation.map(f3).unwrap_or_default();
    for k in stakes {
        let Some((st, off)) = k.at else { continue };
        let p = k.point;
        s += &format!("{},{},{},{},{},{},{}", p.number, crate::sview::csv_field(&p.desc), f3(p.northing), f3(p.easting), z(p), format_station(st, 3), f3(off));
        if let Some(pr) = prof {
            let fz = pr.elevation_at(a.station_to_internal(st));
            s += &format!(",{},{}", fz.map(f3).unwrap_or_default(), match (fz, p.elevation) {
                (Some(f), Some(e)) => f3(cut_fill(f, e)),
                _ => String::new(),
            });
        }
        s.push('\n');
    }
    let off: Vec<&Stake> = stakes.iter().filter(|k| k.at.is_none()).collect();
    if !off.is_empty() {
        s += "\nOff the alignment\nPoint,Description,Northing,Easting,Elevation\n";
        for k in off {
            let p = k.point;
            s += &format!("{},{},{},{},{}\n", p.number, crate::sview::csv_field(&p.desc), f3(p.northing), f3(p.easting), z(p));
        }
    }
    s
}

#[cfg(test)]
mod report_tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::{Profile, Pvi, VCurve};
    use civil_engine::Point;

    /// Crest K 10 at 1+150: +2 % then −2 %, so L = 40.
    fn crest() -> Vec<Pvi> {
        vec![Pvi::new(1100.0, 102.0), Pvi { curve: Some(VCurve::Parabola { length: None, k: Some(10.0) }), ..Pvi::new(1150.0, 103.0) }, Pvi::new(1200.0, 102.0)]
    }

    fn sta(s: f64) -> String {
        format_station(s, 3)
    }

    #[test]
    fn profile_station_list_and_cut_fill() {
        let steps: Vec<f64> = (0..=5).map(|k| 1100.0 + 20.0 * k as f64).chain([1080.0, 1220.0]).collect();
        let list = profile_station_list(&crest(), &steps).unwrap();
        let got: Vec<(f64, &str)> = list.iter().map(|(s, w)| (*s, w.as_str())).collect();
        assert_eq!(got, [
            (1100.0, "PVI 1"),
            (1120.0, ""),
            (1130.0, "BVC 2"),
            (1140.0, ""),
            (1150.0, "PVI 2/High 2"),
            (1160.0, ""),
            (1170.0, "EVC 2"),
            (1180.0, ""),
            (1200.0, "PVI 3"),
        ]);
        assert_eq!(cut_fill(102.8, 102.7), 102.8 - 102.7);
        assert!(cut_fill(101.0, 102.0) < 0.0, "below the ground is cut (negative)");
        let fg = Profile::new(&crest()).unwrap();
        let eg = Profile::new(&[Pvi::new(1000.0, 102.7), Pvi::new(1300.0, 102.7)]).unwrap();
        let csv = profile_stations_csv(&list, &fg, Some(&eg), &sta);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "Station,Point,Elevation,Grade%,EG Elevation,Cut/Fill (+ fill)");
        assert_eq!(lines[1], "1+100.000,PVI 1,102.000,2.000,102.700,-0.700");
        assert_eq!(lines[5], "1+150.000,PVI 2/High 2,102.800,0.000,102.700,0.100");
    }

    #[test]
    fn vertical_curve_rows() {
        let csv = vertical_curve_report(&crest(), &sta).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], "2,1+150.000,103.000,Crest,Parabola,2.000,-2.000,4.000,40.000,20.000,20.000,10.000,1+130.000,102.600,1+170.000,102.600,1+150.000,102.800,");
        // A circular curve reports its radius.
        let mut p = crest();
        p[1].curve = Some(VCurve::Circular { length: None, radius: Some(1000.0) });
        assert!(vertical_curve_report(&p, &sta).unwrap().lines().nth(1).unwrap().ends_with(",1000.000"));
    }

    fn sample() -> Alignment {
        let p0 = Point::new(0.0, 0.0);
        let p1 = p0.polar(30f64.to_radians(), 300.0);
        let p2 = p1.polar(70f64.to_radians(), 300.0);
        Alignment::new(&AlignmentData { name: Some("Main Road".into()), coord_geom: from_pis(&[Pi::new(p0, None), Pi::new(p1, Some(200.0)), Pi::new(p2, None)]).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn station_and_curve_rows() {
        let csv = station_curve_report(&sample());
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 4);
        let head: Vec<&str> = lines[0].split(',').collect();
        assert_eq!(&head[..6], ["Element", "Start station", "End station", "Start", "End", "Length"]);
        let col = |name: &str| head.iter().position(|h| *h == name).unwrap();
        let cells = |i: usize| lines[i].split(',').map(str::to_owned).collect::<Vec<_>>();
        // A seconds mark is a quote, so the cell is quoted (CSV).
        assert_eq!(cells(1)[col("Direction")], "\"N 30°00'00.0\"\" E\"");
        assert_eq!(cells(1)[col("Radius")], "");
        assert_eq!(cells(2)[col("Radius")], "200.000 right");
        assert_eq!(cells(2)[col("Length")], "139.626");
        assert_eq!(cells(2)[col("Direction")], "");
        assert!(cells(3)[0].starts_with("Line (3 of 3)"));
    }

    #[test]
    fn stakeout_left_and_right_of_the_curve() {
        let a = sample();
        let c = &a.elements[1];
        let (mid, s_mid) = (c.point_at(c.length() / 2.0).unwrap(), c.sta_start() + c.length() / 2.0);
        // Direction at the curve's middle is 50°; right is 140°.
        let pt = |n: u32, p: Point| civil_engine::points::CogoPoint { number: n, name: None, northing: p.n, easting: p.e, elevation: Some(10.0), desc: format!("P{n}"), layer: None };
        let pts = [pt(1, mid.polar(140f64.to_radians(), 5.0)), pt(2, mid.polar(-40f64.to_radians(), 5.0)), pt(3, Point::new(-500.0, -500.0))];
        let st = stakes(&a, &pts);
        let (s1, o1) = st[0].at.unwrap();
        let (s2, o2) = st[1].at.unwrap();
        assert!((s1 - s_mid).abs() < 1e-6 && (o1 - 5.0).abs() < 1e-6, "{s1} {o1}");
        assert!((s2 - s_mid).abs() < 1e-6 && (o2 + 5.0).abs() < 1e-6, "{s2} {o2}");
        assert!(st[2].at.is_none());
        // Exactly abreast of the start and of the end (as RD_POINTALIGN
        // places them): beside the alignment, not off it.
        let (s0, s1) = (a.start, a.end());
        let ends = [pt(4, s0.polar(120f64.to_radians(), 3.6)), pt(5, s0.polar(-60f64.to_radians(), 3.6)), pt(6, s1.polar(160f64.to_radians(), 3.6)), pt(7, s1.polar(-20f64.to_radians(), 3.6))];
        for (k, want) in stakes(&a, &ends).iter().zip([(0.0, 3.6), (0.0, -3.6), (a.length, 3.6), (a.length, -3.6)]) {
            let (s, o) = k.at.unwrap_or_else(|| panic!("point {} is beside the alignment", k.point.number));
            assert!((s - want.0).abs() < 1e-6 && (o - want.1).abs() < 1e-6, "point {}: {s} {o}", k.point.number);
        }
        let flat = Profile::new(&[Pvi::new(0.0, 12.0), Pvi::new(a.length, 12.0)]).unwrap();
        let csv = stakeout_report(&a, &st, Some(&flat));
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "Point,Description,Northing,Easting,Elevation,Station,Offset,Profile Elevation,Cut/Fill (+ fill)");
        assert!(lines[1].starts_with("1,P1,") && lines[1].ends_with(",5.000,12.000,2.000"), "{}", lines[1]);
        assert!(lines[2].ends_with(",-5.000,12.000,2.000"));
        assert_eq!(&lines[4..], ["Off the alignment", "Point,Description,Northing,Easting,Elevation", "3,P3,-500.000,-500.000,10.000"]);
    }
}
