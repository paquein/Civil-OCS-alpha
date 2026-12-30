// SPDX-License-Identifier: LGPL-2.1-or-later
//! LandXML 1.x reader: units, alignments (CoordGeom lines, curves and
//! spirals) and station equations, read into `civil_engine` stored types.
//! The writer is in [`write`].
//! Ported from Road `modules/landxml/` (© Hakan Seven).
//!
//! Differences from Road, all on purpose:
//! - Directions (`dir`, `dirStart`, `dirEnd`) are ignored: files disagree on
//!   whether they are azimuths or math angles (Civil 3D's export writes
//!   `90° - azimuth`), and Start/End, Start/Center and Start/PI already fix
//!   the geometry. The engine derives every direction from those coordinates.
//!   Trusting an azimuth turned drawn station ticks and labels away from the
//!   alignment (bug #972); Road converts only files without a
//!   `CoordinateSystem`, which still misreads the other convention.
//! - `dd.mmss` angles are converted from degrees-minutes-seconds. Road reads
//!   them as decimal degrees.
//! - An alignment with an element that fails to parse is skipped with a
//!   warning. Road drops just the element and keeps a gap in the alignment.
//! - Linear units are converted to metres (Civil 3D scales an imported file
//!   to the drawing's units): Imperial feet and US survey feet, and metric
//!   kilometres, centimetres and millimetres. Road ignores the linear unit.

use civil_engine::alignment::data::{
    AlignmentData, CurveData, ElementData, LineData, Rotation, SpiralData, StaEquationData,
};
use civil_engine::points::CogoPoint;
use civil_engine::profile::{ProfileData, Pvi, Source, VCurve};
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::Point;
use roxmltree::{Document, Node};

pub mod write;

#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// What was read from one file.
#[derive(Debug, Clone, Default)]
pub struct LandXml {
    pub alignments: Vec<AlignmentData>,
    /// `CgPoint`s. A numeric name becomes the number; others keep the name
    /// and get number 0 (numbered when added to a project).
    pub points: Vec<CogoPoint>,
    /// Named `CgPoints` groups: group name and the names of its points.
    pub point_groups: Vec<(String, Vec<String>)>,
    /// TIN `Surface`s (visible faces only).
    pub surfaces: Vec<SurfaceData>,
    /// `Profile/ProfAlign` and `ProfSurf` of the alignments read.
    pub profiles: Vec<ProfileData>,
    /// For each profile, the index in `alignments` of the alignment element it was read from.
    pub profile_owner: Vec<usize>,
    /// `CoordinateSystem`, if the file names one.
    pub coord_system: Option<civil_engine::coords::CoordSystem>,
    /// Things skipped or assumed, for the user.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum AngleUnit {
    Radians,
    DecimalDegrees,
    DdMmSs,
    Grads,
    Mils,
}

impl AngleUnit {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "radians" => Self::Radians,
            "decimal degrees" | "degrees" => Self::DecimalDegrees,
            "decimal dd.mmss" | "dd.mmss" => Self::DdMmSs,
            "grads" => Self::Grads,
            "mils" => Self::Mils,
            _ => return None,
        })
    }

    fn to_radians(self, v: f64) -> f64 {
        match self {
            Self::Radians => v,
            Self::DecimalDegrees => v.to_radians(),
            Self::DdMmSs => dms_to_degrees(v).to_radians(),
            Self::Grads => v * std::f64::consts::PI / 200.0,
            Self::Mils => v * std::f64::consts::PI / 3200.0,
        }
    }
}

/// `dd.mmss` → decimal degrees (for example 30.1530 → 30.258333…).
fn dms_to_degrees(v: f64) -> f64 {
    let a = v.abs();
    let d = a.trunc();
    let m = ((a - d) * 100.0 + 1e-9).trunc();
    let s = ((a - d) * 100.0 - m) * 100.0;
    v.signum() * (d + m / 60.0 + s / 3600.0)
}

struct Units {
    angular: AngleUnit,
    /// Metres per file unit.
    scale: f64,
    /// km/h per file speed unit: mph in a file in feet, else km/h.
    speed: f64,
}

/// Metres per LandXML `linearUnit`.
fn metres_per(unit: &str) -> Option<f64> {
    Some(match unit {
        "meter" => 1.0,
        "kilometer" => 1000.0,
        "centimeter" => 0.01,
        "millimeter" => 0.001,
        "foot" => 0.3048,
        "USSurveyFoot" => 1200.0 / 3937.0,
        "inch" => 0.0254,
        "mile" => 1609.344,
        _ => return None,
    })
}

/// Multiply every length in what was read by `k` (file units → metres).
fn scale_all(out: &mut LandXml, k: f64) {
    use civil_engine::alignment::data::ElementData;
    let pt = |p: &mut civil_engine::Point| {
        p.n *= k;
        p.e *= k;
    };
    let opt = |v: &mut Option<f64>| {
        if let Some(x) = v {
            *x *= k;
        }
    };
    for a in &mut out.alignments {
        opt(&mut a.length);
        opt(&mut a.sta_start);
        if let Some(p) = &mut a.start {
            pt(p);
        }
        for eq in &mut a.sta_equations {
            eq.sta_back *= k;
            eq.sta_ahead *= k;
            opt(&mut eq.sta_internal);
        }
        for s in &mut a.design_speeds {
            s.station *= k;
        }
        for e in &mut a.coord_geom {
            match e {
                ElementData::Line(l) => {
                    opt(&mut l.sta_start);
                    pt(&mut l.start);
                    pt(&mut l.end);
                    opt(&mut l.length);
                }
                ElementData::Curve(c) => {
                    opt(&mut c.sta_start);
                    pt(&mut c.start);
                    pt(&mut c.center);
                    pt(&mut c.end);
                    if let Some(p) = &mut c.pi {
                        pt(p);
                    }
                    for v in [&mut c.length, &mut c.chord, &mut c.tangent, &mut c.mid_ord, &mut c.external] {
                        opt(v);
                    }
                }
                ElementData::Spiral(s) => {
                    opt(&mut s.sta_start);
                    pt(&mut s.start);
                    pt(&mut s.pi);
                    pt(&mut s.end);
                    s.length *= k;
                    s.radius_start *= k;
                    s.radius_end *= k;
                    for v in [&mut s.total_x, &mut s.total_y, &mut s.tan_long, &mut s.tan_short, &mut s.constant, &mut s.chord] {
                        opt(v);
                    }
                }
            }
        }
    }
    for p in &mut out.points {
        p.northing *= k;
        p.easting *= k;
        opt(&mut p.elevation);
    }
    for s in &mut out.surfaces {
        for v in &mut s.tin.vertices {
            for c in v.iter_mut() {
                *c *= k;
            }
        }
    }
    for p in &mut out.profiles {
        for q in &mut p.pvis {
            q.station *= k;
            q.elevation *= k;
            match &mut q.curve {
                Some(VCurve::Parabola { length, k: kv }) => {
                    opt(length);
                    opt(kv);
                }
                Some(VCurve::Unsymmetric { length_in, length_out }) => {
                    *length_in *= k;
                    *length_out *= k;
                }
                Some(VCurve::Circular { length, radius }) => {
                    opt(length);
                    opt(radius);
                }
                None => {}
            }
        }
        for g in &mut p.gaps {
            g[0] *= k;
            g[1] *= k;
        }
    }
}

/// Parse a LandXML document; lengths come back in metres.
pub fn parse(xml: &str) -> Result<LandXml, Error> {
    let doc = Document::parse(xml).map_err(|e| Error(format!("Failed to parse LandXML file: {e}")))?;
    let mut warnings = Vec::new();
    let units = read_units(doc.root_element(), &mut warnings)?;
    let mut out = parse_in_file_units(xml)?;
    if units.scale != 1.0 {
        scale_all(&mut out, units.scale);
    }
    if units.speed != 1.0 {
        for s in out.alignments.iter_mut().flat_map(|a| &mut a.design_speeds) {
            s.speed_kmh *= units.speed;
        }
    }
    Ok(out)
}

fn parse_in_file_units(xml: &str) -> Result<LandXml, Error> {
    let doc = Document::parse(xml).map_err(|e| Error(format!("Failed to parse LandXML file: {e}")))?;
    let root = doc.root_element();
    let mut out = LandXml::default();
    let units = read_units(root, &mut out.warnings)?;
    out.coord_system = read_coord_system(root);
    read_cgpoints(root, &mut out);
    read_surfaces(root, &mut out);

    let Some(alignments) = child(root, "Alignments") else {
        if out.points.is_empty() && out.surfaces.is_empty() {
            out.warnings.push("No Alignments element found in LandXML file".into());
        }
        return Ok(out);
    };
    for (i, a) in children(alignments, "Alignment").enumerate() {
        let label = a.attribute("name").map_or_else(|| format!("#{}", i + 1), |n| format!("'{n}'"));
        match read_alignment(a, &units, &mut out.warnings) {
            Ok(mut data) => {
                // An unnamed alignment takes the name its profiles carry, so
                // two unnamed ones stay distinct and the profiles attach.
                let name = data.name.clone().unwrap_or_else(|| format!("Alignment {}", i + 1));
                data.name = Some(name.clone());
                read_profiles(a, &name, &mut out);
                out.alignments.push(data);
            }
            Err(e) => out.warnings.push(format!("Alignment {label} skipped: {e}")),
        }
    }
    if out.alignments.is_empty() {
        out.warnings.push("No Alignment elements found in LandXML file".into());
    }
    Ok(out)
}

/// `CgPoints` as Road reads them: points are `CgPoint`s with a name and
/// "N E [Z]" text, at any depth; a named `CgPoints` holding `pntRef`
/// references is a group. Road calls the rest "Ungrouped Points"; we
/// simply don't group them.
fn read_cgpoints(root: Node, out: &mut LandXml) {
    let containers: Vec<Node> = root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "CgPoints").collect();
    for c in &containers {
        for p in children(*c, "CgPoint") {
            let (Some(name), Some(text)) = (p.attribute("name"), p.text()) else { continue };
            let tokens: Vec<&str> = text.split(|ch: char| ch == ',' || ch.is_whitespace()).filter(|v| !v.is_empty()).collect();
            if tokens.len() < 2 {
                out.warnings.push(format!("CgPoint '{name}' has no coordinates, skipped"));
                continue;
            }
            // Northing, easting and the optional elevation must all be
            // numbers: a skipped token would shift the rest (`0 x 10` must
            // not become northing 0, easting 10).
            let nums: Option<Vec<f64>> = tokens.iter().take(3).map(|v| v.parse::<f64>().ok()).collect();
            let Some(nums) = nums.filter(|v| v.iter().all(|v| v.is_finite())) else {
                out.warnings.push(format!("CgPoint '{name}' has a coordinate that is not a finite number, skipped"));
                continue;
            };
            if out.points.iter().any(|q| q.name.as_deref() == Some(name) || q.number.to_string() == name) {
                continue; // the same point listed again
            }
            let (number, pname) = match name.parse::<u32>() {
                Ok(n) if n > 0 => (n, None),
                _ => (0, Some(name.to_owned())),
            };
            // Road: `code` is the description when there is no `desc`.
            let desc = p.attribute("desc").or(p.attribute("code")).unwrap_or("").to_owned();
            out.points.push(CogoPoint { number, name: pname, northing: nums[0], easting: nums[1], elevation: nums.get(2).copied(), desc, layer: None });
        }
        if let Some(group) = c.attribute("name") {
            let refs: Vec<String> = c
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "CgPoint")
                .filter_map(|n| n.attribute("pntRef").map(str::to_owned))
                .collect();
            if !refs.is_empty() {
                out.point_groups.push((group.to_owned(), refs));
            }
        }
    }
}

/// `Surfaces/Surface/Definition` with `Pnts` (`<P id>N E Z</P>`) and
/// `Faces` (`<F>id id id</F>`), as Road reads them. Faces marked invisible
/// (`i="1"`, Civil 3D's hidden triangles) are left out; faces are turned
/// counter-clockwise. Only `surfType="TIN"` (the default) is read.
fn read_surfaces(root: Node, out: &mut LandXml) {
    let Some(surfaces) = child(root, "Surfaces") else { return };
    for (k, s) in children(surfaces, "Surface").enumerate() {
        let name = s.attribute("name").map_or_else(|| format!("Surface {}", k + 1), str::to_owned);
        let Some(def) = child(s, "Definition") else {
            out.warnings.push(format!("Surface '{name}' has no Definition, skipped"));
            continue;
        };
        if let Some(t) = def.attribute("surfType").filter(|t| !t.eq_ignore_ascii_case("TIN")) {
            out.warnings.push(format!("Surface '{name}' is a {t} surface; only TIN is supported, skipped"));
            continue;
        }
        let mut index = std::collections::HashMap::new();
        let mut vertices = Vec::new();
        for p in child(def, "Pnts").into_iter().flat_map(|n| children(n, "P")) {
            let (Some(id), Some(text)) = (p.attribute("id"), p.text()) else { continue };
            let tokens: Vec<&str> = text.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).collect();
            if tokens.len() < 3 {
                out.warnings.push(format!("Surface '{name}': point {id} has no elevation, skipped"));
                continue;
            }
            // A skipped or non-finite token would shift the coordinates.
            let v: Option<Vec<f64>> = tokens.iter().take(3).map(|x| x.parse::<f64>().ok()).collect();
            let Some(v) = v.filter(|v| v.iter().all(|x| x.is_finite())) else {
                out.warnings.push(format!("Surface '{name}': point {id} has a coordinate that is not a finite number, skipped"));
                continue;
            };
            index.insert(id.to_owned(), vertices.len() as u32);
            vertices.push([v[0], v[1], v[2]]);
        }
        let (mut triangles, mut bad) = (Vec::new(), 0);
        for f in child(def, "Faces").into_iter().flat_map(|n| children(n, "F")) {
            if f.attribute("i") == Some("1") {
                continue;
            }
            let ids: Vec<Option<u32>> = f.text().unwrap_or("").split_whitespace().map(|id| index.get(id).copied()).collect();
            let [Some(a), Some(b), Some(c)] = ids[..] else {
                bad += 1;
                continue;
            };
            let [pa, pb, pc] = [a, b, c].map(|i| vertices[i as usize]);
            // Counter-clockwise with x = easting, y = northing.
            let cross = (pb[1] - pa[1]) * (pc[0] - pa[0]) - (pc[1] - pa[1]) * (pb[0] - pa[0]);
            if cross.abs() < 1e-12 {
                bad += 1;
                continue;
            }
            triangles.push(if cross > 0.0 { [a, b, c] } else { [a, c, b] });
        }
        if bad > 0 {
            out.warnings.push(format!("Surface '{name}': {} with unknown points or no area skipped", civil_engine::format::plural(bad, "face")));
        }
        if triangles.is_empty() {
            out.warnings.push(format!("Surface '{name}' has no faces, skipped"));
            continue;
        }
        out.surfaces.push(SurfaceData {
            name,
            desc: s.attribute("desc").map(str::to_owned),
            definition: Definition::Tin,
            style: SurfaceStyle::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin: Tin { vertices, triangles },
        });
    }
}

/// `Profile` elements of an alignment, as Road reads them: `ProfAlign`
/// (PVI, ParaCurve, UnsymParaCurve and CircCurve elements, each holding
/// "station elevation") and `ProfSurf` (a `PntList2D` of station/elevation
/// pairs). Stations are kept as written.
fn read_profiles(a: Node, alignment: &str, out: &mut LandXml) {
    // A skipped token would shift the rest of a station/elevation list, so
    // the whole list must be numbers.
    let nums = |t: &str| -> Option<Vec<f64>> {
        t.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).map(|x| x.parse::<f64>().ok()).collect()
    };
    let attr = |n: Node, k: &str| n.attribute(k).and_then(|v| v.parse::<f64>().ok()).filter(|v: &f64| v.is_finite());
    for prof in children(a, "Profile") {
        for (k, pa) in children(prof, "ProfAlign").enumerate() {
            let name = pa.attribute("name").map_or_else(|| format!("Profile {}", k + 1), str::to_owned);
            let mut pvis = Vec::new();
            for e in pa.children().filter(|n| n.is_element()) {
                let tag = e.tag_name().name();
                let Some(v) = nums(e.text().unwrap_or("")) else {
                    out.warnings.push(format!("Profile '{name}': {tag} text '{}' is not numbers, skipped", e.text().unwrap_or("").trim()));
                    continue;
                };
                if v.len() < 2 {
                    out.warnings.push(format!("Profile '{name}': {tag} without a station and elevation, skipped"));
                    continue;
                }
                warn_non_finite_attrs(e, &["length", "kValue", "lengthIn", "lengthOut", "radius"], &format!("Profile '{name}' {tag}"), &mut out.warnings);
                let curve = match tag {
                    "PVI" => None,
                    "ParaCurve" => Some(VCurve::Parabola { length: attr(e, "length"), k: attr(e, "kValue") }),
                    "UnsymParaCurve" => match (attr(e, "lengthIn"), attr(e, "lengthOut")) {
                        (Some(i), Some(o)) => Some(VCurve::Unsymmetric { length_in: i, length_out: o }),
                        _ => {
                            out.warnings.push(format!("Profile '{name}': UnsymParaCurve at {} without lengthIn/lengthOut, used as a PVI", v[0]));
                            None
                        }
                    },
                    "CircCurve" => Some(VCurve::Circular { length: attr(e, "length"), radius: attr(e, "radius") }),
                    _ => continue,
                };
                pvis.push(Pvi { station: v[0], elevation: v[1], curve });
            }
            push_profile(out, name, alignment, pa.attribute("desc"), Source::Layout, pvis, Vec::new());
        }
        for (k, ps) in children(prof, "ProfSurf").enumerate() {
            let name = ps.attribute("name").map_or_else(|| format!("Surface profile {}", k + 1), str::to_owned);
            // Several PntList2D are runs with gaps between (off the surface).
            let (mut pvis, mut gaps) = (Vec::new(), Vec::new());
            for list in children(ps, "PntList2D") {
                let text = list.text().unwrap_or("");
                let Some(v) = nums(text) else {
                    out.warnings.push(format!("Profile '{name}': PntList2D text '{}' is not numbers, run skipped", text.trim()));
                    continue;
                };
                if v.len() % 2 != 0 {
                    out.warnings.push(format!("Profile '{name}': PntList2D has an odd number of values, the last is ignored"));
                }
                let run: Vec<Pvi> = v.as_chunks::<2>().0.iter().map(|c| Pvi::new(c[0], c[1])).collect();
                if let (Some(last), Some(first)) = (pvis.last().map(|p: &Pvi| p.station), run.first()) {
                    gaps.push([last, first.station]);
                }
                pvis.extend(run);
            }
            let surface = ps.attribute("surfRef").unwrap_or(&name).to_owned();
            // Our offset, written as a Feature property (see write.rs).
            let offset = children(ps, "Feature")
                .flat_map(|f| children(f, "Property"))
                .find(|p| p.attribute("label") == Some("offset"))
                .and_then(|p| p.attribute("value")?.parse().ok())
                .unwrap_or(0.0);
            push_profile(out, name, alignment, ps.attribute("desc"), Source::Surface { surface, offset }, pvis, gaps);
        }
    }
}

fn push_profile(out: &mut LandXml, name: String, alignment: &str, desc: Option<&str>, source: Source, mut pvis: Vec<Pvi>, gaps: Vec<[f64; 2]>) {
    pvis.dedup_by(|b, a| (b.station - a.station).abs() < 1e-9);
    let p = ProfileData { name, alignment: alignment.to_owned(), desc: desc.map(str::to_owned), source, pvis, gaps, offset_of: None, superimposed_of: None };
    // A non-finite station or elevation is a corrupt file, not a profile to
    // guess at: every elevation drawn from it would be NaN.
    if let Some(q) = p.pvis.iter().find(|q| !q.station.is_finite() || !q.elevation.is_finite()) {
        let what = match (q.station.is_finite(), q.elevation.is_finite()) {
            (true, _) => format!("at station {} has an elevation that is not a finite number", q.station),
            (false, true) => format!("has a station that is not a finite number (elevation {})", q.elevation),
            (false, false) => "has a station and an elevation that are not finite numbers".into(),
        };
        out.warnings.push(format!("Profile '{}' of '{alignment}' skipped: a PVI {what}", p.name));
        return;
    }
    if let Some(g) = p.gaps.iter().find(|g| !g[0].is_finite() || !g[1].is_finite()) {
        out.warnings.push(format!("Profile '{}' of '{alignment}' skipped: a gap {} to {} is not a finite range", p.name, g[0], g[1]));
        return;
    }
    match p.profile() {
        Ok(_) => {
            out.profile_owner.push(out.alignments.len());
            out.profiles.push(p)
        }
        Err(e) => out.warnings.push(format!("Profile '{}' of '{alignment}' skipped: {e}", p.name)),
    }
}

/// `CoordinateSystem` attributes, with the EPSG code of a
/// `HorizontalCoordinateSystem` child when the element has none (Road's order).
fn read_coord_system(root: Node) -> Option<civil_engine::coords::CoordSystem> {
    let c = child(root, "CoordinateSystem")?;
    let a = |k: &str| c.attribute(k).map(str::to_owned).filter(|v| !v.trim().is_empty());
    let mut cs = civil_engine::coords::CoordSystem {
        name: a("name"),
        desc: a("desc"),
        epsg_code: a("epsgCode"),
        ogc_wkt_code: a("ogcWktCode"),
        horizontal_datum: a("horizontalDatum"),
        vertical_datum: a("verticalDatum"),
    };
    if cs.epsg_code.is_none() {
        cs.epsg_code = child(c, "HorizontalCoordinateSystem").and_then(|h| h.attribute("epsgCode")).map(str::to_owned);
    }
    Some(cs)
}

fn read_units(root: Node, warnings: &mut Vec<String>) -> Result<Units, Error> {
    let mut units = Units { angular: AngleUnit::DecimalDegrees, scale: 1.0, speed: 1.0 };
    let Some(u) = child(root, "Units") else {
        warnings.push("No Units element found, using metres and decimal degrees".into());
        return Ok(units);
    };
    let Some(m) = child(u, "Metric").or_else(|| child(u, "Imperial")) else {
        warnings.push("No Metric or Imperial Units element found, using metres and decimal degrees".into());
        return Ok(units);
    };
    let imperial = m.tag_name().name() == "Imperial";
    let lin = m.attribute("linearUnit").unwrap_or(if imperial { "foot" } else { "meter" });
    units.scale = metres_per(lin).ok_or_else(|| Error(format!("Linear unit '{lin}' is not supported")))?;
    if matches!(lin, "foot" | "USSurveyFoot") {
        units.speed = 1.609_344;
    }
    if units.scale != 1.0 {
        warnings.push(format!("Lengths in {lin} converted to metres"));
    }
    // `directionUnit` only describes the ignored `dir` attributes; `delta`,
    // `theta` and the other angles follow `angularUnit`.
    if let Some(v) = m.attribute("angularUnit") {
        match AngleUnit::parse(v) {
            Some(unit) => units.angular = unit,
            None => warnings.push(format!("Unknown angularUnit '{v}', using decimal degrees")),
        }
    }
    Ok(units)
}

fn read_alignment(a: Node, units: &Units, warnings: &mut Vec<String>) -> Result<AlignmentData, Error> {
    let mut data = AlignmentData {
        name: a.attribute("name").map(str::to_owned),
        desc: a.attribute("desc").map(str::to_owned),
        length: num(a, "length"),
        sta_start: num(a, "staStart"),
        start: child(a, "Start").and_then(|n| n.text()).map(parse_point).transpose()?,
        ..Default::default()
    };
    let label = a.attribute("name").map_or_else(|| "Alignment".to_owned(), |n| format!("Alignment '{n}'"));
    warn_non_finite_attrs(a, &["length", "staStart"], &label, warnings);
    for eq in children(a, "StaEquation") {
        // Road keeps only equations with both stations.
        match (num(eq, "staBack"), num(eq, "staAhead")) {
            (Some(sta_back), Some(sta_ahead)) => data.sta_equations.push(StaEquationData {
                sta_back,
                sta_ahead,
                sta_internal: num(eq, "staInternal"),
                desc: eq.attribute("desc").map(str::to_owned),
            }),
            _ => warnings.push("A StaEquation without finite staBack and staAhead was skipped".into()),
        }
    }
    // Our alignment type, written as a Feature property (see write.rs).
    if let Some(v) = children(a, "Feature").flat_map(|f| children(f, "Property")).find(|p| p.attribute("label") == Some("alignmentType")).and_then(|p| p.attribute("value")) {
        match civil_engine::alignment::AlignmentKind::parse(v) {
            Some(k) => data.kind = Some(k),
            None => warnings.push(format!("Unknown alignment type '{v}' ignored")),
        }
    }
    // LandXML 1.2: <DesignSpeed staStart="…">speed</DesignSpeed>; a
    // `speed` attribute is accepted too.
    for ds in children(a, "DesignSpeed") {
        let speed = num(ds, "speed").or_else(|| ds.text().and_then(|t| t.trim().parse().ok()));
        match (num(ds, "staStart"), speed) {
            (Some(station), Some(speed_kmh)) if station.is_finite() && speed_kmh.is_finite() && speed_kmh > 0.0 => {
                data.design_speeds.push(civil_engine::alignment::DesignSpeed { station, speed_kmh })
            }
            _ => warnings.push("A DesignSpeed without staStart or speed was skipped".into()),
        }
    }
    let Some(geom) = child(a, "CoordGeom") else {
        return Err(Error("no CoordGeom".into()));
    };
    for e in geom.children().filter(Node::is_element) {
        let tag = e.tag_name().name();
        match tag {
            "Line" => warn_non_finite_attrs(e, &["staStart", "length"], tag, warnings),
            "Curve" => warn_non_finite_attrs(e, &["staStart", "length", "radius", "delta", "chord", "tangent", "midOrd", "external"], tag, warnings),
            // radiusStart/radiusEnd may be INF: the straight end of a spiral.
            "Spiral" => warn_non_finite_attrs(
                e,
                &["staStart", "length", "theta", "totalX", "totalY", "tanLong", "tanShort", "constant", "chord"],
                tag,
                warnings,
            ),
            _ => {}
        }
        let parsed = match tag {
            "Line" => read_line(e, units).map(ElementData::Line),
            "Curve" => read_curve(e, units).map(ElementData::Curve),
            "Spiral" => read_spiral(e, units).map(ElementData::Spiral),
            _ => {
                warnings.push(format!("Unknown geometry type '{tag}' skipped"));
                continue;
            }
        };
        data.coord_geom.push(parsed.map_err(|err| Error(format!("{tag}: {err}")))?);
    }
    if data.coord_geom.is_empty() {
        return Err(Error("no geometry".into()));
    }
    Ok(data)
}

fn read_line(e: Node, _u: &Units) -> Result<LineData, Error> {
    Ok(LineData {
        name: e.attribute("name").map(str::to_owned),
        desc: e.attribute("desc").map(str::to_owned),
        sta_start: num(e, "staStart"),
        start: point(e, "Start")?,
        end: point(e, "End")?,
        length: num(e, "length"),
        // The `dir` attribute is ignored: real files disagree on whether it is
        // an azimuth or a math angle (Civil 3D's export writes the latter),
        // and Start/End already fix the line exactly.
        dir: None,
    })
}

fn read_curve(e: Node, u: &Units) -> Result<CurveData, Error> {
    let rot = match e.attribute("rot") {
        Some("ccw") => Rotation::Ccw,
        Some(_) => Rotation::Cw,
        None => return Err(Error("missing 'rot'".into())),
    };
    Ok(CurveData {
        name: e.attribute("name").map(str::to_owned),
        desc: e.attribute("desc").map(str::to_owned),
        sta_start: num(e, "staStart"),
        rot,
        start: point(e, "Start")?,
        center: point(e, "Center")?,
        end: point(e, "End")?,
        pi: child(e, "PI").and_then(|n| n.text()).map(parse_point).transpose()?,
        crv_type: e.attribute("crvType").map(str::to_owned),
        length: num(e, "length"),
        delta: num(e, "delta").map(|v| u.angular.to_radians(v)),
        // Ignored like `dir` on lines: Start, Center and `rot` fix the curve,
        // and the engine derives both tangents from them.
        dir_start: None,
        dir_end: None,
        chord: num(e, "chord"),
        tangent: num(e, "tangent"),
        mid_ord: num(e, "midOrd"),
        external: num(e, "external"),
    })
}

fn read_spiral(e: Node, u: &Units) -> Result<SpiralData, Error> {
    let rot = match e.attribute("rot") {
        Some("ccw") => Rotation::Ccw,
        Some("cw") => Rotation::Cw,
        Some(r) => return Err(Error(format!("rot must be 'cw' or 'ccw', not '{r}'"))),
        None => return Err(Error("missing 'rot'".into())),
    };
    // The type is checked when the alignment is built.
    let spi_type = e.attribute("spiType").map(str::to_owned);
    let radius = |attr: &str| -> Result<f64, Error> {
        match e.attribute(attr).map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("INF") => Ok(f64::INFINITY),
            Some(v) => match v.parse::<f64>() {
                Ok(r) if !r.is_nan() => Ok(r),
                _ => Err(Error(format!("bad {attr} '{v}'"))),
            },
            None => Err(Error(format!("missing '{attr}'"))),
        }
    };
    Ok(SpiralData {
        name: e.attribute("name").map(str::to_owned),
        desc: e.attribute("desc").map(str::to_owned),
        sta_start: num(e, "staStart"),
        spi_type,
        rot,
        start: point(e, "Start")?,
        pi: point(e, "PI")?,
        end: point(e, "End")?,
        length: num(e, "length").ok_or_else(|| Error("missing 'length'".into()))?,
        radius_start: radius("radiusStart")?,
        radius_end: radius("radiusEnd")?,
        theta: num(e, "theta").map(|v| u.angular.to_radians(v)),
        total_x: num(e, "totalX"),
        total_y: num(e, "totalY"),
        tan_long: num(e, "tanLong"),
        tan_short: num(e, "tanShort"),
        // Ignored like `dir` on lines: Start→PI gives the entry tangent, and
        // the engine derives the exit one from the turn.
        dir_start: None,
        dir_end: None,
        constant: num(e, "constant"),
        chord: num(e, "chord"),
    })
}

fn child<'a, 'i>(n: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == tag)
}

fn children<'a, 'i: 'a>(n: Node<'a, 'i>, tag: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == tag)
}

/// Numeric attribute. Like Road, an unparsable value counts as missing; so
/// does a non-finite one (NaN, inf), which would otherwise become geometry.
/// Inf is meaningful only for a spiral radius, read by [`read_spiral`].
fn num(n: Node, attr: &str) -> Option<f64> {
    n.attribute(attr).and_then(|v| v.trim().parse().ok()).filter(|v: &f64| v.is_finite())
}

/// Warn that a non-finite number in `attrs` is read as missing, rather than
/// letting `num` drop it silently. Spiral radii are left out: "INF" is a
/// straight end and is legitimate.
fn warn_non_finite_attrs(n: Node, attrs: &[&str], label: &str, warnings: &mut Vec<String>) {
    for attr in attrs {
        let Some(v) = n.attribute(*attr) else { continue };
        if let Ok(x) = v.trim().parse::<f64>() {
            if !x.is_finite() {
                warnings.push(format!("{label}: {attr}=\"{v}\" is not a finite number, ignored"));
            }
        }
    }
}

fn point(n: Node, tag: &str) -> Result<Point, Error> {
    match child(n, tag).and_then(|c| c.text()) {
        Some(t) => parse_point(t),
        None => Err(Error(format!("missing {tag} point"))),
    }
}

/// "n e [z]", space or comma separated, in file order (northing first).
/// A coordinate that is not a finite number (NaN, inf) is refused: it would
/// poison every station, length and offset computed from the element.
fn parse_point(text: &str) -> Result<Point, Error> {
    let bad = || Error(format!("Invalid point format: {}", text.trim()));
    let mut it = text.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty());
    let mut next = || it.next().ok_or_else(bad)?.parse::<f64>().map_err(|_| bad());
    let p = Point::new(next()?, next()?);
    if !(p.n.is_finite() && p.e.is_finite()) {
        return Err(Error(format!("Point '{}' has a coordinate that is not a finite number", text.trim())));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dms() {
        assert!((dms_to_degrees(30.1530) - (30.0 + 15.0 / 60.0 + 30.0 / 3600.0)).abs() < 1e-9);
        assert!((dms_to_degrees(-0.3) - (-0.5)).abs() < 1e-9);
    }

    #[test]
    fn points() {
        assert_eq!(parse_point(" 1.5 2.5 9 ").unwrap(), Point::new(1.5, 2.5));
        assert_eq!(parse_point("1,2").unwrap(), Point::new(1.0, 2.0));
        assert!(parse_point("1").is_err());
    }
}
