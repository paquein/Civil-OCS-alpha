// SPDX-License-Identifier: GPL-3.0-or-later
//! Parcels (Civil 3D's sites and parcels): `RD_PARCEL` (create from
//! polylines, from segments, or a right of way from an alignment),
//! `RD_PARCELSUB` (Parcel Layout: slide line, swing line, free form,
//! automatic layout), `RD_PARCELEDIT` (renumber, rename, use, merge,
//! delete a segment, move a vertex), `RD_PARCELLABEL`, `RD_PARCELTABLE`,
//! `RD_PARCELREPORT` (area, map check, legal description in English or
//! Spanish), `RD_PARCELLIST` and `RD_PARCELDELETE`.
//!
//! The data is the project's (`parcels/<site>/site.json`, see
//! `civil_engine::parcel`); the drawing holds each site's segments, labels
//! and tables ([`crate::parceldraw`]), redrawn after every change in one
//! undo group.

use super::*;
use civil_engine::parcel::bearing::{self as brg, Lang};
use civil_engine::parcel::geom::{self, Seg, P2};
use civil_engine::parcel::layout::{self, Method, Remainder, Rules};
use civil_engine::parcel::{self as parcel, text as ptext, Kind, Parcel, SegStyle, Site};
use civil_engine::report::{Cell, ColKind, Report};

use crate::parceldraw::{self as pdraw, TableKind};
use crate::rptout::{self, Output};

// ── Shared ──────────────────────────────────────────────────────────────

fn number(k: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"))
}

fn positive(k: &str, v: &str) -> Result<f64, String> {
    number(k, v).and_then(|x| if x > 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs a number above 0")) })
}

fn non_negative(k: &str, v: &str) -> Result<f64, String> {
    number(k, v).and_then(|x| if x >= 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs 0 or more")) })
}

/// `x,y` (or `x:y`), drawing coordinates.
fn point(k: &str, v: &str) -> Result<P2, String> {
    let (x, y) = v.split_once([',', ':']).ok_or_else(|| format!("{k}={v}: write x,y"))?;
    Ok([number(k, x)?, number(k, y)?])
}

fn yes_no(k: &str, v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" | "true" => Ok(true),
        "no" | "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

/// A typed name (`_` for spaces).
fn typed(v: &str) -> String {
    v.replace('_', " ").trim().to_owned()
}

/// Hex handles from `a,b,c` (a leading `#` allowed).
fn handles(k: &str, v: &str) -> Result<Vec<Handle>, String> {
    let mut out = Vec::new();
    for h in v.split(',').map(|h| h.trim().trim_start_matches('#')).filter(|h| !h.is_empty()) {
        let n = u64::from_str_radix(h, 16).map_err(|_| format!("{k}: bad handle '{h}'"))?;
        out.push(Handle::from(n));
    }
    if out.is_empty() {
        return Err(format!("{k}= needs one or more handles"));
    }
    Ok(out)
}

/// Options as a map, refusing any not in `keys`.
struct Opts {
    list: Vec<(String, String)>,
    words: Vec<String>,
}

impl Opts {
    fn parse(args: &str, cmd: &str, keys: &[&str]) -> Result<Self, String> {
        let (list, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: {cmd} takes handles as POLY= or SEGMENTS="));
        }
        for (k, _) in &list {
            if !keys.contains(&k.as_str()) {
                return Err(format!("Unknown option '{k}' ({})", keys.iter().map(|k| format!("{k}=")).collect::<Vec<_>>().join(", ")));
            }
        }
        Ok(Self { list, words: rest.split_whitespace().map(|w| w.to_ascii_uppercase()).collect() })
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.list.iter().rev().find(|(x, _)| x == k).map(|(_, v)| v.as_str())
    }
    fn has(&self, w: &str) -> bool {
        self.words.iter().any(|x| x == w)
    }
    fn site(&self) -> String {
        self.get("SITE").map(typed).unwrap_or_default()
    }
}

/// Redraw site `s` (segments, labels) in the drawing.
pub(super) fn draw_site(host: &mut dyn HostApi, p: &Project, s: &Site) {
    draw::ensure_layers(host);
    let tag = pdraw::tag(&s.name);
    draw::erase_tagged(host, &[pdraw::LAYER_PROP_LINE, pdraw::LAYER_PROP_LABL], &tag);
    draw::add_tagged(host, pdraw::site_entities(s, p.label_set().text_height), &tag);
}

/// Redraw the tables of `s` at the places the site keeps
/// ([`civil_engine::parcel::TablePlaces`]), with the rows the site has now.
/// A table that is not drawn is drawn only when `put_back` (a Restore: the
/// site is as it was, its tables with it); after an edit only the drawn
/// ones follow, so a table the user erased stays erased. A table drawn
/// before places were kept has none and stays as drawn. How many were drawn.
pub(super) fn draw_tables(host: &mut dyn HostApi, p: &Project, s: &Site, put_back: bool) -> usize {
    let h = p.label_set().text_height;
    let mut drawn = 0;
    for kind in TableKind::ALL {
        let Some(at) = kind.place(s) else { continue };
        let tag = pdraw::table_tag(&s.name, kind.word());
        let erased = draw::erase_tagged(host, &[pdraw::LAYER_PROP], &tag);
        if erased > 0 || put_back {
            draw::add_tagged(host, pdraw::table_entities(s, kind, at, h), &tag);
            drawn += 1;
        }
    }
    drawn
}

/// Save `s`, redraw it and its drawn tables, one undo group named `cmd`,
/// then `msg`.
fn commit(host: &mut dyn HostApi, p: &Project, s: &Site, cmd: &str, msg: &str) -> Result<(), String> {
    parcel::save(&p.dir, s)?;
    host.push_undo(&undo_cmd(cmd));
    draw_site(host, p, s);
    draw_tables(host, p, s, false);
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!("Civil-OCS: {msg}"));
    Ok(())
}

/// One line per parcel of `s`.
fn summary_lines(s: &Site) -> Vec<String> {
    s.shapes()
        .iter()
        .map(|sh| {
            let kind = if sh.parcel.kind == Kind::Row { " (right of way)" } else { "" };
            let usage = if sh.parcel.use_.is_empty() { String::new() } else { format!(", use {}", sh.parcel.use_) };
            format!("  {} {}{kind}: {:.2} m² ({:.4} ha), perimeter {:.3} m{usage}", sh.parcel.number, sh.parcel.display_name(), sh.area, sh.area / 10_000.0, sh.perimeter)
        })
        .collect()
}

/// The segments an entity gives: lines, arcs, circles, polylines.
pub(crate) fn entity_segments(e: &EntityType) -> Option<(Vec<Seg>, bool)> {
    let xy = |x: f64, y: f64| [x, y];
    match e {
        EntityType::Line(l) => Some((vec![Seg::line(xy(l.start.x, l.start.y), xy(l.end.x, l.end.y))], false)),
        EntityType::Arc(a) => {
            let c = xy(a.center.x, a.center.y);
            let at = |t: f64| [c[0] + a.radius * t.cos(), c[1] + a.radius * t.sin()];
            let sweep = (a.end_angle - a.start_angle).rem_euclid(std::f64::consts::TAU);
            Some((vec![Seg::arc(at(a.start_angle), at(a.end_angle), (sweep / 4.0).tan())], false))
        }
        EntityType::Circle(c) => {
            let (x, y, r) = (c.center.x, c.center.y, c.radius);
            Some((vec![Seg::arc([x + r, y], [x - r, y], 1.0), Seg::arc([x - r, y], [x + r, y], 1.0)], true))
        }
        EntityType::LwPolyline(l) => {
            let v = &l.vertices;
            if v.len() < 2 {
                return None;
            }
            let n = if l.is_closed { v.len() } else { v.len() - 1 };
            let segs = (0..n).map(|i| {
                let (a, b) = (&v[i], &v[(i + 1) % v.len()]);
                Seg::arc(xy(a.location.x, a.location.y), xy(b.location.x, b.location.y), a.bulge)
            });
            Some((segs.filter(|s| s.chord() > geom::SNAP).collect(), l.is_closed))
        }
        EntityType::Polyline(l) => {
            let v: Vec<P2> = l.vertices.iter().map(|q| xy(q.location.x, q.location.y)).collect();
            let closed = l.is_closed();
            (v.len() >= 2).then(|| {
                let n = if closed { v.len() } else { v.len() - 1 };
                ((0..n).map(|i| Seg::line(v[i], v[(i + 1) % v.len()])).filter(|s| s.chord() > geom::SNAP).collect(), closed)
            })
        }
        EntityType::Polyline3D(l) => {
            let v: Vec<P2> = l.vertices.iter().map(|q| xy(q.position.x, q.position.y)).collect();
            let closed = l.flags.closed;
            (v.len() >= 2).then(|| {
                let n = if closed { v.len() } else { v.len() - 1 };
                ((0..n).map(|i| Seg::line(v[i], v[(i + 1) % v.len()])).filter(|s| s.chord() > geom::SNAP).collect(), closed)
            })
        }
        _ => None,
    }
}

const USAGE: &str = "RD_PARCEL POLY=<handles> | SEGMENTS=<handles> | ROW ALIGN=<alignment> LEFT=<m> RIGHT=<m> [WIDTH=<m>] [FROM=] [TO=], with [SITE=] [NAME=] [USE=]";

/// `RD_PARCEL ROW`'s widths and its band along `a` (shared with the
/// dialog).
fn row_spec(o: &Opts, a: &civil_engine::alignment::Alignment) -> Result<(f64, f64, Vec<Seg>), String> {
    let (mut left, mut right) = (None, None);
    if let Some(w) = o.get("WIDTH") {
        let w = positive("WIDTH", w)?;
        left = Some(w / 2.0);
        right = Some(w / 2.0);
    }
    if let Some(v) = o.get("LEFT") {
        left = Some(non_negative("LEFT", v)?);
    }
    if let Some(v) = o.get("RIGHT") {
        right = Some(non_negative("RIGHT", v)?);
    }
    let (left, right) = (left.ok_or("ROW needs LEFT= and RIGHT= (or WIDTH=)")?, right.ok_or("ROW needs LEFT= and RIGHT= (or WIDTH=)")?);
    let s0 = match o.get("FROM") {
        Some(v) => a.station_to_internal(parse_station(v)?),
        None => a.internal_start(),
    };
    let s1 = match o.get("TO") {
        Some(v) => a.station_to_internal(parse_station(v)?),
        None => a.internal_start() + a.length,
    };
    let band = parcel::row_band(a, left, right, s0.max(a.internal_start()), s1.min(a.internal_start() + a.length))?;
    Ok((left, right, band))
}

// ── RD_PARCEL ───────────────────────────────────────────────────────────

/// `RD_PARCEL POLY=<h>[,…] | SEGMENTS=<h>[,…] | ROW ALIGN=<name>
/// LEFT=<m> RIGHT=<m> [WIDTH=<m>] [FROM=<sta>] [TO=<sta>]`, with `[SITE=]
/// [NAME=] [USE=] [DESC=]`: parcels from closed polylines (each one a
/// parcel; neighbours share their common edge), from lines, arcs and
/// polylines that enclose regions (each region a parcel), or a right of
/// way along an alignment, cut out of the parcels it crosses. Bare,
/// [`dialogs::ParcelDialog`] asks (and selects the objects after its OK).
pub fn parcel_cmd(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(dialogs::ParcelDialog::new(&p))));
            return Ok(());
        }
        let o = Opts::parse(args, "RD_PARCEL", &["POLY", "SEGMENTS", "ALIGN", "LEFT", "RIGHT", "WIDTH", "FROM", "TO", "SITE", "NAME", "USE", "DESC"])?;
        let mut site = parcel::site_or_new(&p.dir, &o.site());
        let before: Vec<u32> = site.parcels.iter().map(|q| q.number).collect();
        let msg;
        if o.has("ROW") {
            let an = o.get("ALIGN").ok_or("ROW needs ALIGN=<alignment>")?;
            let a = load(host, &typed(an))?;
            let (left, right, band) = row_spec(&o, &a)?;
            let mut row = Parcel::new(0, [0.0, 0.0]);
            row.kind = Kind::Row;
            row.alignment = a.name.clone();
            row.name = o.get("NAME").map(typed);
            row.use_ = o.get("USE").map(typed).unwrap_or_else(|| "Right of way".into());
            let areas_before: Vec<(u32, f64)> = site.shapes().iter().map(|s| (s.parcel.number, s.area)).collect();
            let r = site.add_band(&band, row)?;
            let after = site.shapes();
            let new_rows: Vec<&parcel::Shape> = after.iter().filter(|s| s.parcel.kind == Kind::Row && !before.contains(&s.parcel.number)).collect();
            let area: f64 = new_rows.iter().map(|s| s.area).sum();
            // The lots it took its area from (Civil 3D clips them).
            let clipped: Vec<String> = areas_before
                .iter()
                .filter(|(n, a)| after.iter().find(|s| s.parcel.number == *n).is_none_or(|s| s.area < a - 1e-6))
                .map(|(n, _)| n.to_string())
                .collect();
            msg = format!(
                "site '{}': right of way along '{}' ({left} m left, {right} m right, {area:.2} m²{}){}{}.",
                site.name,
                a.name.clone().unwrap_or_default(),
                if new_rows.len() > 1 { format!(" in {} parcels", new_rows.len()) } else { String::new() },
                if clipped.is_empty() { String::new() } else { format!(", clipping {} {}", one_or(clipped.len(), "parcel", "parcels"), clipped.join(", ")) },
                if r.text().is_empty() { String::new() } else { format!("; {}", r.text()) }
            );
        } else if let Some(v) = o.get("POLY") {
            let hs = handles("POLY", v)?;
            let found = host.entities_batch(&hs)?;
            let mut rings = Vec::new();
            for (h, e) in hs.iter().zip(found) {
                let e = e.ok_or_else(|| format!("Object {:X} is not in the drawing.", u64::from(*h)))?;
                let (segs, closed) = entity_segments(&e).ok_or_else(|| format!("Object {:X} is not a polyline or circle.", u64::from(*h)))?;
                let closes = segs.first().zip(segs.last()).is_some_and(|(f, l)| geom::same(f.a, l.b));
                if !(closed || closes) || segs.len() < 2 && !closed {
                    return Err(format!("Object {:X} is not closed: give closed polylines with POLY=, or SEGMENTS= for lines that enclose regions.", u64::from(*h)));
                }
                let mut ring = segs;
                if !geom::same(ring[0].a, ring[ring.len() - 1].b) {
                    let (a, b) = (ring[ring.len() - 1].b, ring[0].a);
                    ring.push(Seg::line(a, b));
                }
                if geom::ring_area(&ring).abs() < 1e-6 {
                    return Err(format!("Object {:X} encloses no area.", u64::from(*h)));
                }
                rings.push(ring);
            }
            for ring in &rings {
                site.add_segments(ring);
            }
            // Each polyline's seed: so its parcel takes its inside, named.
            for ring in &rings {
                let ccw: Vec<Seg> = if geom::ring_area(ring) < 0.0 { ring.iter().rev().map(Seg::reversed).collect() } else { ring.clone() };
                let seed = geom::interior_point(&ccw);
                if !site.parcels.iter().any(|q| geom::in_ring(&ccw, q.seed)) {
                    let mut q = Parcel::new(site.next_number(), seed);
                    q.name = o.get("NAME").map(typed).filter(|_| rings.len() == 1);
                    q.use_ = o.get("USE").map(typed).unwrap_or_default();
                    q.description = o.get("DESC").map(typed).unwrap_or_default();
                    site.parcels.push(q);
                }
            }
            let r = site.resolve();
            msg = format!("site '{}': {} added{}.", site.name, plural(rings.len(), "polyline"), if r.text().is_empty() { String::new() } else { format!("; {}", r.text()) });
        } else if let Some(v) = o.get("SEGMENTS") {
            let hs = handles("SEGMENTS", v)?;
            let found = host.entities_batch(&hs)?;
            let mut segs = Vec::new();
            for (h, e) in hs.iter().zip(found) {
                let e = e.ok_or_else(|| format!("Object {:X} is not in the drawing.", u64::from(*h)))?;
                let (s, _) = entity_segments(&e).ok_or_else(|| format!("Object {:X} is not a line, arc, circle or polyline.", u64::from(*h)))?;
                segs.extend(s);
            }
            site.add_segments(&segs);
            let r = site.resolve();
            for n in &r.created {
                if let Some(q) = site.parcels.iter_mut().find(|q| q.number == *n) {
                    q.use_ = o.get("USE").map(typed).unwrap_or_default();
                }
            }
            msg = format!("site '{}': {} added{}.", site.name, plural(segs.len(), "segment"), if r.text().is_empty() { "; no new closed region".into() } else { format!("; {}", r.text()) });
        } else {
            return Err(format!("Give POLY=, SEGMENTS= or ROW ALIGN=. {USAGE}"));
        }
        let made = site.parcels.iter().filter(|q| !before.contains(&q.number)).count();
        for l in summary_lines(&site) {
            host.push_output(&l);
        }
        commit(host, &p, &site, "RD_PARCEL", &format!("{msg} {}, {} in all.", plural(made, "new parcel"), site.parcels.len()))
    });
}

// ── RD_PARCELSUB ────────────────────────────────────────────────────────

/// The frontage of `ring`: along `ALIGN=` when given, else along the
/// site's right of way.
fn frontage_of(host: &dyn HostApi, site: &Site, ring: &[Seg], align: Option<&str>) -> Result<Vec<Seg>, String> {
    match align {
        Some(a) => {
            let al = load(host, &typed(a))?;
            Ok(parcel::frontage_on_alignment(&al, ring))
        }
        None => {
            let rows = site.row_rings();
            Ok(parcel::frontage(ring, &|s| parcel::on_rows(&rows, s)))
        }
    }
}

/// What `RD_PARCELSUB`'s options ask for (shared with its dialog).
enum SubSpec {
    /// FREE: the line through `a` in direction `d`.
    Free { a: P2, d: P2 },
    Layout { method: Method, rules: Rules },
}

/// Read `RD_PARCELSUB`'s method and rules from its options.
fn sub_spec(o: &Opts) -> Result<SubSpec, String> {
    if o.has("FREE") {
        let a = point("A", o.get("A").ok_or("FREE needs A=x,y")?)?;
        let d = match (o.get("B"), o.get("BEARING")) {
            (Some(b), _) => geom::sub(point("B", b)?, a),
            (None, Some(b)) => geom::from_azimuth(brg::parse(b).ok_or_else(|| format!("BEARING={b}: write N45-30-15E or an azimuth in degrees"))?),
            _ => return Err("FREE needs B=x,y or BEARING=".into()),
        };
        return Ok(SubSpec::Free { a, d });
    }
    let method = if o.has("SWING") {
        Method::Swing(point("PIVOT", o.get("PIVOT").ok_or("SWING needs PIVOT=x,y")?)?)
    } else if o.has("SLIDE") {
        match (o.get("BEARING"), o.get("ANGLE")) {
            (Some(_), Some(_)) => return Err("Give BEARING= or ANGLE=, not both.".into()),
            (Some(b), None) => Method::SlideBearing(brg::parse(b).ok_or_else(|| format!("BEARING={b}: write N45-30-15E or an azimuth in degrees"))?),
            (None, Some(a)) => {
                let deg = number("ANGLE", a)?;
                if !(1.0..=179.0).contains(&deg) {
                    return Err(format!("ANGLE={a}: between 1 and 179 degrees to the frontage"));
                }
                Method::SlideAngle(deg.to_radians())
            }
            (None, None) => Method::SlideAngle(std::f64::consts::FRAC_PI_2),
        }
    } else {
        return Err("Give SLIDE, SWING or FREE.".into());
    };
    let min_area = o.get("MINAREA").map(|v| non_negative("MINAREA", v)).transpose()?.unwrap_or(0.0);
    let area = match o.get("AREA") {
        Some(v) => positive("AREA", v)?,
        None if min_area > 0.0 => min_area,
        None => return Err("Give AREA=<m²> (or MINAREA=).".into()),
    };
    let remainder = match o.get("REMAINDER") {
        Some(v) => Remainder::parse(v).ok_or_else(|| format!("REMAINDER={v}: LAST, NEW or EVEN"))?,
        None => Remainder::Last,
    };
    let rules = Rules {
        area,
        min_area,
        min_frontage: o.get("FRONTAGE").map(|v| positive("FRONTAGE", v)).transpose()?,
        setback: o.get("SETBACK").map(|v| non_negative("SETBACK", v)).transpose()?.unwrap_or(0.0),
        auto: o.has("AUTO"),
        remainder,
    };
    Ok(SubSpec::Layout { method, rules })
}

/// `RD_PARCELSUB SLIDE|SWING|FREE PARCEL=<n|name> [SITE=] …`: Civil 3D's
/// Parcel Layout on one parcel. SLIDE and SWING take `AREA=` (m²; the
/// minimum area when unset), `MINAREA=`, `FRONTAGE=<m> [SETBACK=<m>]`
/// (minimum frontage at the setback), `AUTO` (lot after lot) with
/// `REMAINDER=LAST|NEW|EVEN`, and the frontage along the site's right of
/// way or `ALIGN=`. SLIDE lines go at `BEARING=` or at `ANGLE=` degrees to
/// the frontage (90 unless set); SWING lines from `PIVOT=x,y`. FREE adds
/// the line through `A=x,y` to `B=x,y` (or at `BEARING=`) across the
/// parcel. The new lots get the next numbers; the parcel keeps its number
/// on the last piece. Bare, [`dialogs::SubDialog`] asks.
pub fn parcel_sub(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = dialogs::SubDialog::new(&p).ok_or("The project has no lots to subdivide (make parcels with RD_PARCEL).")?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let o = Opts::parse(args, "RD_PARCELSUB", &["PARCEL", "SITE", "AREA", "MINAREA", "FRONTAGE", "SETBACK", "BEARING", "ANGLE", "PIVOT", "REMAINDER", "ALIGN", "A", "B", "USE"])?;
        let mut site = parcel::find_site(&p.dir, &o.site())?;
        let n = site.find(o.get("PARCEL").ok_or("Give the parcel with PARCEL=<number or name>.")?)?;
        let shape = site.shape(n).ok_or_else(|| format!("Parcel {n} is not closed."))?;
        if shape.parcel.kind == Kind::Row {
            return Err(format!("Parcel {n} is a right of way; subdivide lots."));
        }
        let usage = o.get("USE").map(typed);
        let (method, rules) = match sub_spec(&o)? {
            SubSpec::Free { a, d } => {
                let cut = layout::free_cut(&shape.ring, a, d)?;
                site.add_segments(&[cut]);
                let r = site.resolve();
                if let Some(u) = &usage {
                    for c in &r.created {
                        if let Some(q) = site.parcels.iter_mut().find(|q| q.number == *c) {
                            q.use_ = u.clone();
                        }
                    }
                }
                for l in summary_lines(&site) {
                    host.push_output(&l);
                }
                return commit(host, &p, &site, "RD_PARCELSUB", &format!("parcel {n}: free-form line {:.3} m added; {}.", cut.length(), r.text()));
            }
            SubSpec::Layout { method, rules } => (method, rules),
        };
        let area = rules.area;
        let front = frontage_of(host, &site, &shape.ring, o.get("ALIGN"))?;
        let plan = layout::layout(&shape.ring, &front, method, &rules)?;
        if plan.cuts.is_empty() {
            return Err(format!("Parcel {n} ({:.2} m²) holds only one lot of {area} m² by these rules; nothing to cut.", shape.area));
        }
        site.add_segments(&plan.cuts);
        // The new lots in frontage order get the next numbers; the parcel
        // keeps its number on the last piece.
        let k = plan.pieces.len();
        if let Some(q) = site.parcels.iter_mut().find(|q| q.number == n) {
            q.seed = plan.pieces[k - 1].seed;
        }
        let mut made = Vec::new();
        for piece in &plan.pieces[..k - 1] {
            let mut q = Parcel::new(site.next_number(), piece.seed);
            q.use_ = usage.clone().unwrap_or_else(|| shape.parcel.use_.clone());
            made.push(q.number);
            site.parcels.push(q);
        }
        let r = site.resolve();
        // Hunt (Lewvan, a lot wrapped round a right of way that stops short
        // of its edge): the lines cut a non-convex parcel into other pieces
        // than planned, lots merged, and the lot list printed 1500 m² for
        // lots of 878 m². Refuse instead; nothing is saved.
        let shapes = site.shapes();
        for (piece, num) in plan.pieces.iter().zip(made.iter().chain(std::iter::once(&n))) {
            let got = shapes.iter().find(|s| s.parcel.number == *num).map(|s| s.area);
            if !r.merged.is_empty() || got.is_none_or(|a| (a - piece.area).abs() > 0.01_f64.max(piece.area * 1e-6)) {
                return Err(format!(
                    "Parcel {n}'s lot lines cut it into other pieces than the planned lots (lot {num}: {} instead of {:.2} m²); the layout needs a roughly convex parcel. Split it first (RD_PARCELSUB FREE) or use other lines.",
                    got.map_or("no closed lot".to_owned(), |a| format!("{a:.2} m²")),
                    piece.area
                ));
            }
        }
        for (piece, num) in plan.pieces.iter().zip(made.iter().chain(std::iter::once(&n))) {
            host.push_output(&format!("  lot {num}: {:.2} m², frontage at setback {:.3} m", piece.area, piece.frontage));
        }
        let extra = if r.created.is_empty() && r.merged.is_empty() { String::new() } else { format!(" ({})", r.text()) };
        commit(host, &p, &site, "RD_PARCELSUB", &format!("parcel {n} split into {}{extra}.", plural(k, "lot")))
    });
}

// ── RD_PARCELEDIT ───────────────────────────────────────────────────────

/// `RD_PARCELEDIT [SITE=] RENUMBER [PARCEL=a,b,…] [START=1] [STEP=1] |
/// RENAME PARCEL= NAME= | USE PARCEL= USE= [DESC=] | MERGE PARCEL=a,b |
/// DELSEG AT=x,y [TOL=] | MOVE FROM=x,y TO=x,y [TOL=]`.
pub fn parcel_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PARCELEDIT")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let o = Opts::parse(args, "RD_PARCELEDIT", &["SITE", "PARCEL", "START", "STEP", "NAME", "USE", "DESC", "AT", "TOL", "FROM", "TO"])?;
        let mut site = parcel::find_site(&p.dir, &o.site())?;
        let tol = o.get("TOL").map(|v| positive("TOL", v)).transpose()?.unwrap_or(0.5);
        let list = |site: &Site| -> Result<Vec<u32>, String> { o.get("PARCEL").map_or(Ok(Vec::new()), |v| v.split(',').filter(|x| !x.trim().is_empty()).map(|x| site.find(&typed(x))).collect()) };
        let msg = if o.has("RENUMBER") {
            let start = o.get("START").map(|v| v.trim().parse::<u32>().map_err(|_| format!("START={v}: a whole number"))).transpose()?.unwrap_or(1);
            let step = o.get("STEP").map(|v| v.trim().parse::<u32>().ok().filter(|s| *s > 0).ok_or(format!("STEP={v}: a whole number above 0"))).transpose()?.unwrap_or(1);
            let map = site.renumber(&list(&site)?, start, step)?;
            format!("site '{}': renumbered {}.", site.name, map.iter().map(|(a, b)| format!("{a}→{b}")).collect::<Vec<_>>().join(", "))
        } else if o.has("RENAME") {
            let n = *list(&site)?.first().ok_or("RENAME needs PARCEL=")?;
            let name = o.get("NAME").map(typed).ok_or("RENAME needs NAME= (_ for spaces)")?;
            let q = site.parcels.iter_mut().find(|q| q.number == n).expect("found");
            q.name = (!name.is_empty()).then_some(name.clone());
            format!("parcel {n} named '{}'.", q.display_name())
        } else if o.has("USE") {
            let ns = list(&site)?;
            if ns.is_empty() {
                return Err("USE needs PARCEL=".into());
            }
            for n in &ns {
                let q = site.parcels.iter_mut().find(|q| q.number == *n).expect("found");
                if let Some(u) = o.get("USE") {
                    q.use_ = typed(u);
                }
                if let Some(d) = o.get("DESC") {
                    q.description = typed(d);
                }
            }
            format!("use/description of {} {} set.", one_or(ns.len(), "parcel", "parcels"), ns.iter().map(u32::to_string).collect::<Vec<_>>().join(", "))
        } else if o.has("MERGE") {
            let ns = list(&site)?;
            if ns.len() != 2 {
                return Err("MERGE needs PARCEL=a,b (two parcels; b joins a).".into());
            }
            let gone = site.merge(ns[0], ns[1])?;
            format!("parcel {} merged into {} ({} removed).", ns[1], ns[0], plural(gone, "shared segment"))
        } else if o.has("DELSEG") {
            let at = point("AT", o.get("AT").ok_or("DELSEG needs AT=x,y")?)?;
            let (s, r) = site.delete_segment_at(at, tol)?;
            format!("segment {:.3} m long removed{}.", s.length(), if r.text().is_empty() { String::new() } else { format!("; {}", r.text()) })
        } else if o.has("MOVE") {
            let from = point("FROM", o.get("FROM").ok_or("MOVE needs FROM=x,y")?)?;
            let to = point("TO", o.get("TO").ok_or("MOVE needs TO=x,y")?)?;
            let k = site.move_node(from, to, tol)?;
            format!("vertex moved to {:.3}, {:.3} ({} follow; the parcels sharing it change together).", to[0], to[1], plural(k, "segment end"))
        } else {
            return Err("Give RENUMBER, RENAME, USE, MERGE, DELSEG or MOVE.".into());
        };
        for l in summary_lines(&site) {
            host.push_output(&l);
        }
        commit(host, &p, &site, "RD_PARCELEDIT", &msg)
    });
}

// ── RD_PARCELLABEL / RD_PARCELTABLE ─────────────────────────────────────

/// `RD_PARCELLABEL [SITE=] [AREA=yes|no] [SEGMENTS=yes|no]
/// [STYLE=BEARING|AZIMUTH|TAG]`: which labels a site shows; bare it turns
/// segment labels on. The site is redrawn.
pub fn parcel_label(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let o = Opts::parse(args, "RD_PARCELLABEL", &["SITE", "AREA", "SEGMENTS", "STYLE"])?;
        let mut site = parcel::find_site(&p.dir, &o.site())?;
        let mut any = false;
        if let Some(v) = o.get("AREA") {
            site.labels.area = yes_no("AREA", v)?;
            any = true;
        }
        if let Some(v) = o.get("SEGMENTS") {
            site.labels.segments = yes_no("SEGMENTS", v)?;
            any = true;
        }
        if let Some(v) = o.get("STYLE") {
            site.labels.style = match v.trim().to_ascii_uppercase().as_str() {
                "BEARING" | "QUADRANT" => SegStyle::Bearing,
                "AZIMUTH" => SegStyle::Azimuth,
                "TAG" | "TAGS" => SegStyle::Tag,
                _ => return Err(format!("STYLE={v}: BEARING, AZIMUTH or TAG")),
            };
            site.labels.segments = true;
            any = true;
        }
        if !any {
            site.labels.segments = true;
        }
        let style = match site.labels.style {
            SegStyle::Bearing => "bearing and distance",
            SegStyle::Azimuth => "azimuth and distance",
            SegStyle::Tag => "table tags",
        };
        let msg = format!("site '{}': area labels {}, segment labels {}{}.", site.name, if site.labels.area { "on" } else { "off" }, if site.labels.segments { "on" } else { "off" }, if site.labels.segments { format!(" ({style})") } else { String::new() });
        commit(host, &p, &site, "RD_PARCELLABEL", &msg)
    });
}

/// `RD_PARCELTABLE AREA|LINE|CURVE [SITE=] [AT=x,y]`: a parcel area table,
/// or the line or curve table (whose tags `L1`, `C1` the segment labels
/// then show), at `AT=` (right of the site unless given), on `C-PROP`.
/// Its place is kept with the site (`tables` in `site.json`).
pub fn parcel_table(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PARCELTABLE")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let o = Opts::parse(args, "RD_PARCELTABLE", &["SITE", "AT"])?;
        let kind = o.words.iter().find_map(|w| TableKind::parse(w)).ok_or("Give AREA, LINE or CURVE.")?;
        let mut site = parcel::find_site(&p.dir, &o.site())?;
        let h = p.label_set().text_height;
        let at = match o.get("AT") {
            Some(v) => point("AT", v)?,
            // Drawn again with no place given, a table stays where it is kept.
            None if kind.place(&site).is_some() => kind.place(&site).unwrap_or_default(),
            None => {
                let (lo, hi) = site.extents().ok_or_else(|| format!("Site '{}' has no segments.", site.name))?;
                let shift = match kind {
                    TableKind::Area => 0.0,
                    TableKind::Line => 0.35,
                    TableKind::Curve => 0.7,
                };
                [hi[0] + 10.0 * h + shift * (hi[0] - lo[0]).max(60.0 * h), hi[1]]
            }
        };
        let (_, _, rows) = pdraw::table_rows(&site, kind);
        if kind != TableKind::Area {
            site.labels.segments = true;
            site.labels.style = SegStyle::Tag;
        }
        // The place goes into the project with the site, so a Restore or
        // a redraw puts the table back there.
        kind.set_place(&mut site, at);
        parcel::save(&p.dir, &site)?;
        host.push_undo(&undo_cmd("RD_PARCELTABLE"));
        draw::ensure_layers(host);
        let tag = pdraw::table_tag(&site.name, kind.word());
        draw::erase_tagged(host, &[pdraw::LAYER_PROP], &tag);
        draw::add_tagged(host, pdraw::table_entities(&site, kind, at, h), &tag);
        if kind != TableKind::Area {
            draw_site(host, &p, &site);
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: {} table of site '{}' ({}) drawn at {:.3}, {:.3}.", kind.word().to_ascii_lowercase(), site.name, plural(rows.len(), "row"), at[0], at[1]));
        Ok(())
    });
}

// ── RD_PARCELREPORT ─────────────────────────────────────────────────────

/// The parcel area report of `site` (frontage along its right of way, or
/// `align`).
pub(crate) fn area_report(project: &str, site: &Site, only: Option<u32>, align: Option<&civil_engine::alignment::Alignment>) -> Report {
    let mut r = Report::new("Parcel Area Report")
        .header("Project", project)
        .header("Site", site.name.clone())
        .header("Date", civil_engine::report::today())
        .col("Parcel", ColKind::num(0, ""))
        .col("Name", ColKind::Text)
        .col("Use", ColKind::Text)
        .col_total("Area", ColKind::num(2, "m²"))
        // The unit makes the heading "Area (ha)" (hunt: was "Area (ha) (ha)").
        .col_total("Area", ColKind::num(4, "ha"))
        .col("Perimeter", ColKind::metres())
        .col("Frontage", ColKind::metres())
        .col("Centroid X", ColKind::metres())
        .col("Centroid Y", ColKind::metres());
    let rows = site.row_rings();
    for sh in site.shapes().into_iter().filter(|s| only.is_none_or(|n| s.parcel.number == n)) {
        let front = match align {
            Some(a) => parcel::frontage_on_alignment(a, &sh.ring),
            None if sh.parcel.kind == Kind::Lot => parcel::frontage(&sh.ring, &|s| parcel::on_rows(&rows, s)),
            None => Vec::new(),
        };
        r.row(vec![
            Cell::Num(sh.parcel.number as f64),
            sh.parcel.display_name().into(),
            sh.parcel.use_.clone().into(),
            sh.area.into(),
            (sh.area / 10_000.0).into(),
            sh.perimeter.into(),
            geom::ring_perimeter(&front).into(),
            sh.centroid[0].into(),
            sh.centroid[1].into(),
        ]);
    }
    r.note(match align {
        Some(a) => format!("Frontage: boundary along alignment '{}'.", a.name.clone().unwrap_or_default()),
        None => "Frontage: boundary shared with the right of way.".into(),
    });
    r
}

/// The map check report: each parcel's courses as written and its
/// closure.
pub(crate) fn mapcheck_report(project: &str, site: &Site, only: Option<u32>) -> Report {
    let mut r = Report::new("Parcel Map Check")
        .header("Project", project)
        .header("Site", site.name.clone())
        .header("Date", civil_engine::report::today())
        // The CSV leaves out group headings (their key is a column), so
        // each course says its parcel (hunt: every parcel's courses ran
        // together as 1..n, 1..n).
        .col("Parcel", ColKind::num(0, ""))
        .col("Course", ColKind::num(0, ""))
        .col("Kind", ColKind::Text)
        .col("Bearing", ColKind::Text)
        .col("Distance", ColKind::metres())
        .col("Radius", ColKind::metres())
        .col("Arc Length", ColKind::metres())
        .col("Delta", ColKind::Text)
        .col("End X", ColKind::metres())
        .col("End Y", ColKind::metres());
    for sh in site.shapes().into_iter().filter(|s| only.is_none_or(|n| s.parcel.number == n)) {
        let cs = ptext::courses(&sh.ring);
        let Some(first) = cs.first() else { continue };
        let m = ptext::mapcheck(&cs, first.from());
        r.group(format!("{} — start {:.3}, {:.3}", ptext::title(&sh, Lang::En), first.from()[0], first.from()[1]));
        for (k, (c, end)) in cs.iter().zip(&m.points).enumerate() {
            let mut row: Vec<Cell> = vec![Cell::Num(sh.parcel.number as f64), Cell::Num((k + 1) as f64)];
            match *c {
                ptext::Course::Line { bearing, distance, .. } => row.extend(["Line".into(), brg::quadrant(bearing).into(), distance.into(), Cell::Empty, Cell::Empty, Cell::Empty]),
                ptext::Course::Arc { radius, length, delta, right, chord_bearing, chord, .. } => row.extend([
                    format!("Curve {}", if right { "right" } else { "left" }).into(),
                    format!("{} (chord)", brg::quadrant(chord_bearing)).into(),
                    chord.into(),
                    radius.into(),
                    length.into(),
                    brg::dms_deg(delta.to_degrees()).into(),
                ]),
            }
            row.extend([end[0].into(), end[1].into()]);
            r.row(row);
        }
        r.note(format!(
            "{}: area {}, perimeter {:.3} m; closure error {:.4} m ({} {:.4} m), precision {}.",
            ptext::title(&sh, Lang::En),
            ptext::area_text(sh.area),
            m.perimeter,
            m.error_len,
            brg::quadrant(m.error_bearing),
            m.error_len,
            m.precision_text()
        ));
    }
    r
}

/// The legal descriptions of a site's parcels in `lang`, one per row.
pub(crate) fn legal_report(project: &str, site: &Site, only: Option<u32>, lang: Lang) -> (Report, Vec<String>) {
    let (title, head) = match lang {
        Lang::En => ("Parcel Legal Descriptions", "Description"),
        Lang::Es => ("Descripciones Técnicas de Parcelas", "Descripción"),
    };
    let mut r = Report::new(title).header("Project", project).header("Site", site.name.clone()).header("Date", civil_engine::report::today()).col("Parcel", ColKind::num(0, "")).col(head, ColKind::Text);
    let mut texts = Vec::new();
    for sh in site.shapes().into_iter().filter(|s| only.is_none_or(|n| s.parcel.number == n)) {
        let t = ptext::legal(&sh, lang);
        r.row(vec![Cell::Num(sh.parcel.number as f64), t.clone().into()]);
        texts.push(t);
    }
    r.note(match lang {
        Lang::En => "Courses from the north-west corner, clockwise; bearings to the second, distances in metres.",
        Lang::Es => "Rumbos desde el vértice nor-poniente en sentido horario; rumbos al segundo, distancias en metros.",
    });
    (r, texts)
}

/// `RD_PARCELREPORT AREA|MAPCHECK|LEGAL|* [SITE=] [PARCEL=] [LANG=en|es]
/// [ALIGN=] [OUT=both|csv|html]`: the parcel area report, map check, or
/// legal descriptions (also as `.txt`), written to `reports/`; `*` writes
/// all three. Without SITE= (and PARCEL=) every site is reported. Bare,
/// [`dialogs::ReportDialog`] asks.
pub fn parcel_report(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = dialogs::ReportDialog::new(&p).ok_or("The project has no parcels (make them with RD_PARCEL).")?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let o = Opts::parse(args, "RD_PARCELREPORT", &["SITE", "PARCEL", "LANG", "ALIGN", "OUT"])?;
        let out = o.get("OUT").map(Output::parse).transpose()?.unwrap_or(Output::Both);
        let lang = match o.get("LANG") {
            Some(v) => Lang::parse(v).ok_or_else(|| format!("LANG={v}: en or es"))?,
            None => Lang::En,
        };
        let all = o.has("*") || o.words.is_empty();
        // No SITE= means every site (one PARCEL= needs its site named
        // unless there is only one).
        let sites: Vec<Site> = if o.get("SITE").is_none() && o.get("PARCEL").is_none() { parcel::sites(&p.dir) } else { vec![parcel::find_site(&p.dir, &o.site())?] };
        if sites.is_empty() {
            return Err("The project has no parcels (make them with RD_PARCEL).".into());
        }
        let align = o.get("ALIGN").map(|a| load(host, &typed(a))).transpose()?;
        let kinds: Vec<&str> = if all { vec!["AREA", "MAPCHECK", "LEGAL"] } else { o.words.iter().map(String::as_str).collect() };
        let mut written = Vec::new();
        for site in &sites {
            let only = o.get("PARCEL").map(|v| site.find(&typed(v))).transpose()?;
            let stem = |s: &str| format!("{}_{s}{}", site.name, only.map(|n| format!("_{n}")).unwrap_or_default());
            for k in &kinds {
                match *k {
                    "AREA" | "AREAS" => {
                        let r = area_report(&p.name, site, only, align.as_ref());
                        written.push(rptout::write(&p, &stem("ParcelAreas"), &r, out)?.text());
                    }
                    "MAPCHECK" | "INVERSE" => {
                        let r = mapcheck_report(&p.name, site, only);
                        written.push(rptout::write(&p, &stem("MapCheck"), &r, out)?.text());
                    }
                    "LEGAL" => {
                        let (r, texts) = legal_report(&p.name, site, only, lang);
                        let s = stem(&format!("Legal_{}", lang.token()));
                        written.push(rptout::write(&p, &s, &r, out)?.text());
                        let txt = rptout::reports_dir(&p)?.join(format!("{}.txt", crate::project::file_stem(&s)));
                        civil_engine::history::write(&txt, texts.join("\n\n") + "\n").map_err(|e| format!("Cannot write {}: {e}", txt.display()))?;
                        written.push(format!("TXT {}", txt.display()));
                    }
                    other => return Err(format!("'{other}': give AREA, MAPCHECK, LEGAL or *")),
                }
            }
        }
        for w in &written {
            host.push_output(&format!("  {w}"));
        }
        host.push_info(&format!("Civil-OCS: parcel reports of {} written ({}).", plural(sites.len(), "site"), plural(written.len(), "file set")));
        Ok(())
    });
}

// ── RD_PARCELLIST / RD_PARCELDELETE ─────────────────────────────────────

/// `RD_PARCELLIST [SITE=]`: each site's parcels with area, perimeter and
/// use.
pub fn parcel_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let o = Opts::parse(args, "RD_PARCELLIST", &["SITE"])?;
        let sites = if o.get("SITE").is_some() { vec![parcel::find_site(&p.dir, &o.site())?] } else { parcel::sites(&p.dir) };
        if sites.is_empty() {
            host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no parcels. Make them with RD_PARCEL.", p.name)));
            return Ok(());
        }
        for s in &sites {
            // `+ 0.0`: an empty sum is -0.0, which read `-0.00 m²` for a
            // site whose last parcel was deleted (hunt 3).
            let total: f64 = s.shapes().iter().map(|x| x.area).sum::<f64>() + 0.0;
            host.push_output(&format!("  site {}: {}, {:.2} m² ({:.4} ha)", s.name, plural(s.parcels.len(), "parcel"), total, total / 10_000.0));
            for l in summary_lines(s) {
                host.push_output(&format!("  {l}"));
            }
        }
        host.push_info(&format!("Civil-OCS: {} listed.", plural(sites.len(), "site")));
        Ok(())
    });
}

/// `RD_PARCELDELETE PARCEL=<n|name> [SITE=]` deletes a parcel and the
/// segments only it uses; `RD_PARCELDELETE SITE=<name> ALL` the whole site
/// (its file moves to `parcels/deleted/`), drawing and tables too.
pub fn parcel_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PARCELDELETE")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let o = Opts::parse(args, "RD_PARCELDELETE", &["SITE", "PARCEL"])?;
        let mut site = parcel::find_site(&p.dir, &o.site())?;
        if o.has("ALL") {
            parcel::delete_site(&p.dir, &site.name)?;
            host.push_undo(&undo_cmd("RD_PARCELDELETE"));
            let tag = pdraw::tag(&site.name);
            draw::erase_tagged(host, &[pdraw::LAYER_PROP_LINE, pdraw::LAYER_PROP_LABL], &tag);
            for k in ["AREA", "LINE", "CURVE"] {
                draw::erase_tagged(host, &[pdraw::LAYER_PROP], &pdraw::table_tag(&site.name, k));
            }
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: site '{}' deleted (moved to parcels/deleted).", site.name));
            return Ok(());
        }
        let n = site.find(o.get("PARCEL").ok_or("Give PARCEL=<number or name>, or SITE=<name> ALL.")?)?;
        let gone = site.delete_parcel(n)?;
        commit(host, &p, &site, "RD_PARCELDELETE", &format!("parcel {n} deleted ({} only it used removed); {} left.", plural(gone, "segment"), plural(site.parcels.len(), "parcel")))
    });
}

#[cfg(test)]
#[path = "parcels_tests.rs"]
mod tests;

#[path = "parcel_dialogs.rs"]
mod dialogs;
