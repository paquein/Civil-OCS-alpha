//! LandXML 1.2 writer for points, alignments with their profiles, and TIN
//! surfaces, laid out like Civil 3D's "Export to LandXML": metric units,
//! decimal degrees, points as "northing easting", directions as math angles
//! from east (counter-clockwise, Civil 3D's `dir` convention), and every
//! element's computed attributes. Road has no LandXML export; the reader in
//! this crate reads it back exactly.

use std::fmt::Write;

use civil_engine::alignment::{Alignment, Element, Rotation};
use civil_engine::points::PointStore;
use civil_engine::profile::{ProfileData, Source, VCurve};
use civil_engine::surface::SurfaceData;
use civil_engine::Point;

/// What to export besides alignments.
#[derive(Default)]
pub struct Extras<'a> {
    pub points: Option<&'a PointStore>,
    /// Profiles; each goes inside its alignment.
    pub profiles: &'a [ProfileData],
    pub surfaces: &'a [SurfaceData],
    pub coord_system: Option<&'a civil_engine::coords::CoordSystem>,
}

/// When the file was written, for the `LandXML` `date` and `time` attributes.
pub struct Stamp {
    pub date: String,
    pub time: String,
}

/// A LandXML document holding `alignments`.
pub fn write(project: &str, alignments: &[Alignment], stamp: &Stamp) -> String {
    write_all(project, alignments, &Extras::default(), stamp)
}

/// A LandXML document with alignments, their profiles, points and surfaces.
pub fn write_all(project: &str, alignments: &[Alignment], extras: &Extras, stamp: &Stamp) -> String {
    let mut x = String::new();
    x += "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
    let _ = writeln!(
        x,
        "<LandXML xmlns=\"http://www.landxml.org/schema/LandXML-1.2\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:schemaLocation=\"http://www.landxml.org/schema/LandXML-1.2 http://www.landxml.org/schema/LandXML-1.2/LandXML-1.2.xsd\" \
         date=\"{}\" time=\"{}\" version=\"1.2\" language=\"English\" readOnly=\"false\">",
        esc(&stamp.date),
        esc(&stamp.time)
    );
    x += "  <Units>\n    <Metric areaUnit=\"squareMeter\" linearUnit=\"meter\" volumeUnit=\"cubicMeter\" \
          temperatureUnit=\"celsius\" pressureUnit=\"milliBars\" diameterUnit=\"millimeter\" \
          angularUnit=\"decimal degrees\" directionUnit=\"decimal degrees\"/>\n  </Units>\n";
    if let Some(cs) = extras.coord_system {
        let mut attrs = String::new();
        for (k, v) in [
            ("name", &cs.name),
            ("desc", &cs.desc),
            ("epsgCode", &cs.epsg_code),
            ("ogcWktCode", &cs.ogc_wkt_code),
            ("horizontalDatum", &cs.horizontal_datum),
            ("verticalDatum", &cs.vertical_datum),
        ] {
            if let Some(v) = v {
                let _ = write!(attrs, " {k}=\"{}\"", esc(v));
            }
        }
        let _ = writeln!(x, "  <CoordinateSystem{attrs}/>");
    }
    let _ = writeln!(x, "  <Project name=\"{}\"/>", esc(project));
    let _ = writeln!(
        x,
        "  <Application name=\"Civil-OCS\" manufacturer=\"Civil-OCS\" version=\"{}\"/>",
        env!("CARGO_PKG_VERSION")
    );
    if let Some(store) = extras.points.filter(|s| !s.points.is_empty()) {
        cg_points(&mut x, store);
    }
    if !alignments.is_empty() {
        x += "  <Alignments>\n";
        for a in alignments {
            let name = a.name.as_deref().unwrap_or("Alignment");
            let mut profiles: Vec<&ProfileData> = extras.profiles.iter().filter(|p| p.alignment.eq_ignore_ascii_case(name)).collect();
            // Name order, as the project stores them, so an export of an
            // imported export is the same document (the reader lists a
            // Profile's ProfAlign and ProfSurf children in its own order).
            profiles.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
            alignment(&mut x, a, &profiles);
        }
        x += "  </Alignments>\n";
    }
    if !extras.surfaces.is_empty() {
        x += "  <Surfaces>\n";
        for s in extras.surfaces {
            surface(&mut x, s);
        }
        x += "  </Surfaces>\n";
    }
    x += "</LandXML>\n";
    x
}

/// Points named by number, then each group as a nested `CgPoints` of
/// `pntRef`s (as Civil 3D writes point groups). The built-in All Points
/// group isn't written: the point list above already is it.
fn cg_points(x: &mut String, store: &PointStore) {
    *x += "  <CgPoints>\n";
    for p in &store.points {
        let mut attrs = format!("name=\"{}\"", p.number);
        if !p.desc.is_empty() {
            let _ = write!(attrs, " desc=\"{}\"", esc(&p.desc));
        }
        let z = p.elevation.map(|z| format!(" {z}")).unwrap_or_default();
        let _ = writeln!(x, "    <CgPoint {attrs}>{} {}{z}</CgPoint>", p.northing, p.easting);
    }
    // Groups as their members now (Civil 3D exports the resolved list). The
    // built-in All Points group is the point list itself, so it isn't repeated.
    for g in store.groups.iter().filter(|g| !g.is_all_points()) {
        let _ = writeln!(x, "    <CgPoints name=\"{}\">", esc(&g.name));
        for n in &store.members(&g.name).unwrap_or_default() {
            let _ = writeln!(x, "      <CgPoint pntRef=\"{n}\"/>");
        }
        *x += "    </CgPoints>\n";
    }
    *x += "  </CgPoints>\n";
}

/// A `Profile` holding the alignment's surface profiles (`ProfSurf`, one
/// `PntList2D` per run between gaps) and design profiles (`ProfAlign`).
fn profiles(x: &mut String, alignment: &str, list: &[&ProfileData]) {
    if list.is_empty() {
        return;
    }
    let _ = writeln!(x, "      <Profile name=\"{}\">", esc(alignment));
    for p in list {
        let desc = p.desc.as_ref().map(|d| format!(" desc=\"{}\"", esc(d))).unwrap_or_default();
        match &p.source {
            Source::Surface { surface, offset } => {
                let _ = writeln!(x, "        <ProfSurf name=\"{}\" surfRef=\"{}\"{desc}>", esc(&p.name), esc(surface));
                // LandXML has no offset for a surface profile: a Feature carries it.
                if *offset != 0.0 {
                    let _ = writeln!(x, "          <Feature code=\"Civil-OCS\"><Property label=\"offset\" value=\"{offset}\"/></Feature>");
                }
                let mut run = String::new();
                for (i, q) in p.pvis.iter().enumerate() {
                    if i > 0 && p.gaps.iter().any(|g| (g[0] - p.pvis[i - 1].station).abs() < 1e-9 && (g[1] - q.station).abs() < 1e-9) {
                        let _ = writeln!(x, "          <PntList2D>{}</PntList2D>", run.trim_end());
                        run.clear();
                    }
                    let _ = write!(run, "{} {} ", q.station, q.elevation);
                }
                let _ = writeln!(x, "          <PntList2D>{}</PntList2D>", run.trim_end());
                *x += "        </ProfSurf>\n";
            }
            Source::Layout => {
                let _ = writeln!(x, "        <ProfAlign name=\"{}\"{desc}>", esc(&p.name));
                // Lengths as computed (LandXML curves carry a length).
                let rows = civil_engine::profile::pvi_report(&p.pvis).ok();
                for (i, q) in p.pvis.iter().enumerate() {
                    let at = format!("{} {}", q.station, q.elevation);
                    let len = rows.as_ref().and_then(|r| r[i].curve.as_ref()).map(|c| c.length);
                    match (q.curve, len) {
                        (Some(VCurve::Parabola { .. }), Some(l)) => {
                            let _ = writeln!(x, "          <ParaCurve length=\"{l}\">{at}</ParaCurve>");
                        }
                        (Some(VCurve::Unsymmetric { length_in, length_out }), _) => {
                            let _ = writeln!(x, "          <UnsymParaCurve lengthIn=\"{length_in}\" lengthOut=\"{length_out}\">{at}</UnsymParaCurve>");
                        }
                        (Some(VCurve::Circular { radius, .. }), Some(l)) => {
                            let r = radius.map(|r| format!(" radius=\"{r}\"")).unwrap_or_default();
                            let _ = writeln!(x, "          <CircCurve length=\"{l}\"{r}>{at}</CircCurve>");
                        }
                        _ => {
                            let _ = writeln!(x, "          <PVI>{at}</PVI>");
                        }
                    }
                }
                *x += "        </ProfAlign>\n";
            }
        }
    }
    *x += "      </Profile>\n";
}

/// A TIN surface: points numbered from 1, faces as written in the TIN.
fn surface(x: &mut String, s: &SurfaceData) {
    let desc = s.desc.as_ref().map(|d| format!(" desc=\"{}\"", esc(d))).unwrap_or_default();
    let _ = writeln!(x, "    <Surface name=\"{}\"{desc}>", esc(&s.name));
    *x += "      <Definition surfType=\"TIN\">\n        <Pnts>\n";
    for (i, v) in s.tin.vertices.iter().enumerate() {
        let _ = writeln!(x, "          <P id=\"{}\">{} {} {}</P>", i + 1, v[0], v[1], v[2]);
    }
    *x += "        </Pnts>\n        <Faces>\n";
    for t in &s.tin.triangles {
        let _ = writeln!(x, "          <F>{} {} {}</F>", t[0] + 1, t[1] + 1, t[2] + 1);
    }
    *x += "        </Faces>\n      </Definition>\n    </Surface>\n";
}

fn alignment(x: &mut String, a: &Alignment, profs: &[&ProfileData]) {
    let mut attrs = format!("name=\"{}\" length=\"{}\" staStart=\"{}\"", esc(a.name.as_deref().unwrap_or("Alignment")), a.length, a.sta_start);
    if let Some(d) = &a.desc {
        let _ = write!(attrs, " desc=\"{}\"", esc(d));
    }
    let _ = writeln!(x, "    <Alignment {attrs}>");
    let _ = writeln!(x, "      <Start>{}</Start>", pt(a.start));
    // LandXML 1.2 has no alignment type: a Feature carries it, as for profile offsets.
    if a.kind != civil_engine::alignment::AlignmentKind::Centerline {
        let _ = writeln!(x, "      <Feature code=\"Civil-OCS\"><Property label=\"alignmentType\" value=\"{}\"/></Feature>", a.kind.label());
    }
    *x += "      <CoordGeom>\n";
    for e in &a.elements {
        element(x, e);
    }
    *x += "      </CoordGeom>\n";
    // LandXML 1.2's DesignSpeed: the start as a displayed station, the speed
    // (km/h, the file is metric) as the content.
    for &(at, v) in &a.design_speeds {
        let _ = writeln!(x, "      <DesignSpeed staStart=\"{}\">{v}</DesignSpeed>", a.internal_to_station(at));
    }
    for eq in &a.station_equations {
        let mut attrs = format!("staBack=\"{}\" staAhead=\"{}\" staInternal=\"{}\"", eq.sta_back, eq.sta_ahead, eq.sta_internal);
        if let Some(d) = &eq.desc {
            let _ = write!(attrs, " desc=\"{}\"", esc(d));
        }
        let _ = writeln!(x, "      <StaEquation {attrs}/>");
    }
    profiles(x, a.name.as_deref().unwrap_or("Alignment"), profs);
    *x += "    </Alignment>\n";
}

fn element(x: &mut String, e: &Element) {
    let named = |name: &Option<String>, desc: &Option<String>| {
        let mut s = String::new();
        if let Some(n) = name {
            let _ = write!(s, " name=\"{}\"", esc(n));
        }
        if let Some(d) = desc {
            let _ = write!(s, " desc=\"{}\"", esc(d));
        }
        s
    };
    let rot = |r: Rotation| if r == Rotation::Cw { "cw" } else { "ccw" };
    match e {
        Element::Line(l) => {
            let _ = writeln!(
                x,
                "        <Line{} staStart=\"{}\" length=\"{}\" dir=\"{}\">\n          <Start>{}</Start>\n          <End>{}</End>\n        </Line>",
                named(&l.name, &l.desc),
                l.sta_start,
                l.length,
                math_angle(l.direction),
                pt(l.start),
                pt(l.end)
            );
        }
        Element::Curve(c) => {
            let _ = write!(
                x,
                "        <Curve{} rot=\"{}\" crvType=\"{}\" staStart=\"{}\" length=\"{}\" radius=\"{}\" delta=\"{}\" \
                 dirStart=\"{}\" dirEnd=\"{}\" chord=\"{}\" tangent=\"{}\" midOrd=\"{}\" external=\"{}\">\n\
                 \x20         <Start>{}</Start>\n          <Center>{}</Center>\n          <End>{}</End>\n",
                named(&c.name, &c.desc),
                rot(c.rotation),
                esc(&c.crv_type),
                c.sta_start,
                c.length,
                c.radius,
                degrees(c.delta.abs()),
                math_angle(c.dir_start),
                math_angle(c.dir_end),
                c.chord,
                c.tangent,
                c.mid_ord,
                c.external,
                pt(c.start),
                pt(c.center),
                pt(c.end)
            );
            if let Some(p) = c.pi {
                let _ = writeln!(x, "          <PI>{}</PI>", pt(p));
            }
            *x += "        </Curve>\n";
        }
        Element::Spiral(s) => {
            let _ = writeln!(
                x,
                "        <Spiral{} rot=\"{}\" spiType=\"{}\" staStart=\"{}\" length=\"{}\" radiusStart=\"{}\" radiusEnd=\"{}\" \
                 theta=\"{}\" totalX=\"{}\" totalY=\"{}\" tanLong=\"{}\" tanShort=\"{}\" dirStart=\"{}\" dirEnd=\"{}\" \
                 constant=\"{}\" chord=\"{}\">\n          <Start>{}</Start>\n          <PI>{}</PI>\n          <End>{}</End>\n        </Spiral>",
                named(&s.name, &s.desc),
                rot(s.rotation),
                esc(&s.spi_type),
                s.sta_start,
                s.length,
                radius(s.radius_start),
                radius(s.radius_end),
                degrees(s.theta.abs()),
                s.total_x,
                s.total_y,
                s.tan_long,
                s.tan_short,
                math_angle(s.dir_start),
                math_angle(s.dir_end),
                s.constant,
                s.chord,
                pt(s.start),
                pt(s.pi),
                pt(s.end)
            );
        }
    }
}

/// Shortest text that reads back as the same number.
fn pt(p: Point) -> String {
    format!("{} {}", p.n, p.e)
}

fn radius(r: f64) -> String {
    if r.is_finite() { r.to_string() } else { "INF".into() }
}

/// An angle stored in radians, as the decimal-degrees text that reads back
/// as the same radian value. A degree is 57.3 times coarser than a radian,
/// so the plain `to_degrees()` can land on a value that converts back to a
/// neighbouring radian: one export of an import would then differ in the
/// angle's last digit (and in a curve's derived `dirEnd`). Neighbouring
/// degrees are tried; the change is below a millionth of a degree.
fn degrees(radians: f64) -> f64 {
    let d = radians.to_degrees();
    let step = |n: i64| f64::from_bits((d.to_bits() as i64 + n) as u64);
    for n in 0..=64 {
        if step(n).to_radians() == radians {
            return step(n);
        }
        if n > 0 && d > 0.0 && step(-n).to_radians() == radians {
            return step(-n);
        }
    }
    d
}

/// Travel direction as the file's `dir` values are written: a math angle in
/// decimal degrees from east, counter-clockwise, 0 ≤ a < 360 (Civil 3D's
/// convention; the engine's direction is an azimuth from north, clockwise).
fn math_angle(dir: f64) -> f64 {
    let d = (std::f64::consts::FRAC_PI_2 - dir).to_degrees().rem_euclid(360.0);
    if d >= 360.0 { 0.0 } else { d }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}
