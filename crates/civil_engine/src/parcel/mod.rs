// SPDX-License-Identifier: GPL-3.0-or-later
//! Parcels (Civil 3D): sites holding parcel segments, and parcels as the
//! closed regions those segments enclose, saved as
//! `parcels/<site>/site.json`.
//!
//! Not from Road (Road has no parcels). The model follows Civil 3D's:
//! - A **site** keeps its **segments** (lines and arcs, [`geom::Seg`], in
//!   drawing coordinates x = easting, y = northing) in topological form
//!   ([`topo::normalize`]): split where they meet and never repeated, so
//!   two neighbouring parcels share one segment and editing it changes
//!   both.
//! - A **parcel** is a face of the segments, found by its **seed**, a
//!   point inside it (Civil 3D's parcel label). After any change
//!   ([`Site::resolve`]) each face takes the parcel whose seed lies in it
//!   (a right-of-way parcel first, then the lowest number); a face with no
//!   seed becomes a new parcel with the next number, and parcels whose
//!   seed fell in a face another parcel took are merged into it.
//! - **Properties** come from the face: area (m², ha), perimeter,
//!   centroid; frontage is the longest run of boundary segments along the
//!   road (shared with a right-of-way parcel, or beside an alignment).
//!
//! [`layout`] has Civil 3D's Parcel Layout tools (slide line, swing line,
//! free form, automatic layout), [`text`] the reports (area, map check,
//! legal description in English and Spanish), [`bearing`] the bearing
//! formats.

pub mod bearing;
pub mod geom;
pub mod layout;
pub mod text;
pub mod topo;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use geom::*;

/// The site parcels are made in unless one is named.
pub const DEFAULT_SITE: &str = "Site 1";

/// What a parcel is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Lot,
    /// A right of way (road parcel), from an alignment.
    Row,
}

/// A parcel as the site keeps it; its boundary comes from the segments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Parcel {
    pub number: u32,
    /// The name, when set (`Lot <number>` or `ROW <number>` otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty", rename = "use")]
    pub use_: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// A point inside the parcel (x, y): which face it is.
    pub seed: P2,
    #[serde(default)]
    pub kind: Kind,
    /// The alignment a right of way follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<String>,
}

impl Parcel {
    pub fn new(number: u32, seed: P2) -> Self {
        Self { number, name: None, use_: String::new(), description: String::new(), seed, kind: Kind::Lot, alignment: None }
    }
    pub fn display_name(&self) -> String {
        match &self.name {
            Some(n) if !n.trim().is_empty() => n.clone(),
            _ => match self.kind {
                Kind::Lot => format!("Lot {}", self.number),
                Kind::Row => format!("ROW {}", self.number),
            },
        }
    }
}

/// How a site's parcels are labelled (`RD_PARCELLABEL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegStyle {
    /// Quadrant bearing and distance.
    #[default]
    Bearing,
    /// Azimuth and distance.
    Azimuth,
    /// Table tags (`L1`, `C1`).
    Tag,
}

/// A site's label settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Labels {
    #[serde(default = "yes")]
    pub area: bool,
    #[serde(default)]
    pub segments: bool,
    #[serde(default)]
    pub style: SegStyle,
}

fn yes() -> bool {
    true
}

impl Default for Labels {
    fn default() -> Self {
        Self { area: true, segments: false, style: SegStyle::Bearing }
    }
}

/// Where a site's tables are drawn: the top-left corner of each one that
/// has been placed (`RD_PARCELTABLE`). Kept with the site, so a Restore or
/// a redraw puts each table back where it was (hunt 5: the place was only
/// in the drawing, so a restored site's tables stayed as drawn).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TablePlaces {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<P2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<P2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<P2>,
}

impl TablePlaces {
    pub fn is_empty(&self) -> bool {
        self.area.is_none() && self.line.is_none() && self.curve.is_none()
    }
}

/// A site: its segments and parcels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Site {
    pub name: String,
    #[serde(default)]
    pub segments: Vec<Seg>,
    #[serde(default)]
    pub parcels: Vec<Parcel>,
    #[serde(default)]
    pub labels: Labels,
    /// Where its tables are drawn. A site file from before the places were
    /// kept has none: its tables stay as drawn until placed again.
    #[serde(default, skip_serializing_if = "TablePlaces::is_empty")]
    pub tables: TablePlaces,
}

/// A parcel with its boundary and measures, as the segments are now.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub parcel: Parcel,
    /// Counter-clockwise boundary.
    pub ring: Vec<Seg>,
    pub area: f64,
    pub perimeter: f64,
    pub centroid: P2,
}

/// What [`Site::resolve`] changed: new parcel numbers, parcels merged into
/// another (`(gone, into)`), parcels whose face is gone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resolved {
    pub created: Vec<u32>,
    pub merged: Vec<(u32, u32)>,
    pub removed: Vec<u32>,
}

impl Resolved {
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if !self.created.is_empty() {
            parts.push(format!("new {} {}", if self.created.len() == 1 { "parcel" } else { "parcels" }, nums(&self.created)));
        }
        if !self.merged.is_empty() {
            parts.push(format!("merged {}", self.merged.iter().map(|(g, i)| format!("{g} into {i}")).collect::<Vec<_>>().join(", ")));
        }
        if !self.removed.is_empty() {
            parts.push(format!("{} {} no longer closed, removed", crate::format::one_or(self.removed.len(), "parcel", "parcels"), nums(&self.removed)));
        }
        parts.join("; ")
    }
}

fn nums(v: &[u32]) -> String {
    v.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

impl Site {
    pub fn new(name: &str) -> Self {
        Self { name: name.trim().to_owned(), ..Default::default() }
    }

    pub fn next_number(&self) -> u32 {
        self.parcels.iter().map(|p| p.number).max().unwrap_or(0) + 1
    }

    pub fn parcel(&self, number: u32) -> Option<&Parcel> {
        self.parcels.iter().find(|p| p.number == number)
    }

    /// The parcel a typed reference means: its number, or its name.
    pub fn find(&self, text: &str) -> Result<u32, String> {
        let t = text.trim();
        if let Ok(n) = t.parse::<u32>() {
            if self.parcel(n).is_some() {
                return Ok(n);
            }
        }
        let names: Vec<String> = self.parcels.iter().map(Parcel::display_name).collect();
        match crate::names::find_named(&names, t) {
            Some(i) => Ok(self.parcels[i].number),
            None => Err(format!("Site '{}' has no parcel '{t}' (parcels: {})", self.name, if names.is_empty() { "none".into() } else { names.join(", ") })),
        }
    }

    /// Add segments (put in topological form with the rest).
    pub fn add_segments(&mut self, segs: &[Seg]) {
        let mut all = self.segments.clone();
        all.extend_from_slice(segs);
        self.segments = topo::normalize(&all);
    }

    /// The bounded faces of the segments.
    pub fn faces(&self) -> Vec<Vec<Seg>> {
        topo::faces(&self.segments)
    }

    /// Match faces and parcels (see the module notes).
    pub fn resolve(&mut self) -> Resolved {
        let faces = self.faces();
        let polys: Vec<Vec<P2>> = faces.iter().map(|f| ring_polygon(f)).collect();
        let mut out = Resolved::default();
        let mut taken: Vec<Option<usize>> = vec![None; faces.len()];
        // Right of way first, then by number.
        let mut order: Vec<usize> = (0..self.parcels.len()).collect();
        order.sort_by_key(|&i| (self.parcels[i].kind != Kind::Row, self.parcels[i].number));
        let mut keep = vec![false; self.parcels.len()];
        for &i in &order {
            let seed = self.parcels[i].seed;
            // The smallest face holding the seed (faces don't nest, but a
            // seed exactly on an edge may test inside two).
            let face = (0..faces.len()).filter(|&f| in_polygon(&polys[f], seed)).min_by(|&a, &b| ring_area(&faces[a]).total_cmp(&ring_area(&faces[b])));
            match face {
                Some(f) => match taken[f] {
                    None => {
                        taken[f] = Some(i);
                        keep[i] = true;
                    }
                    Some(j) => out.merged.push((self.parcels[i].number, self.parcels[j].number)),
                },
                None => out.removed.push(self.parcels[i].number),
            }
        }
        let mut parcels: Vec<Parcel> = self.parcels.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| p.clone()).collect();
        let mut next = self.next_number();
        for (f, t) in taken.iter().enumerate() {
            if t.is_none() {
                parcels.push(Parcel::new(next, interior_point(&faces[f])));
                out.created.push(next);
                next += 1;
            }
        }
        parcels.sort_by_key(|p| p.number);
        self.parcels = parcels;
        out
    }

    /// Every parcel with its face (parcels with no face are left out).
    pub fn shapes(&self) -> Vec<Shape> {
        let faces = self.faces();
        let polys: Vec<Vec<P2>> = faces.iter().map(|f| ring_polygon(f)).collect();
        let mut out = Vec::new();
        for p in &self.parcels {
            let face = (0..faces.len()).filter(|&f| in_polygon(&polys[f], p.seed)).min_by(|&a, &b| ring_area(&faces[a]).total_cmp(&ring_area(&faces[b])));
            if let Some(f) = face {
                let ring = faces[f].clone();
                out.push(Shape { parcel: p.clone(), area: ring_area(&ring), perimeter: ring_perimeter(&ring), centroid: ring_centroid(&ring), ring });
            }
        }
        out
    }

    pub fn shape(&self, number: u32) -> Option<Shape> {
        self.shapes().into_iter().find(|s| s.parcel.number == number)
    }

    /// Cut a band (a closed ring, such as a right of way) out of the site,
    /// Civil 3D style. With no parcels yet the whole band becomes parcel
    /// `p`. Otherwise the band is clipped to the parcels it overlaps (their
    /// union): lot lines crossing it go, its sides are added inside the
    /// parcels only, and the parcels' outer edges inside it stay, so its
    /// area comes out of the lots it crosses and the areas still sum to
    /// the total before. A lot cut in two keeps its number on its larger
    /// piece; the other piece becomes a new parcel (the next number).
    /// Segments stay shared (topological form). Each face of the clipped
    /// band is a right-of-way parcel: the largest is `p`, others copies
    /// of it with the next numbers. Refused when the band overlaps none of
    /// the site's parcels.
    pub fn add_band(&mut self, band: &[Seg], p: Parcel) -> Result<Resolved, String> {
        let poly = ring_polygon(band);
        let before = self.shapes();
        let saved = self.clone();
        let old_polys: Vec<Vec<P2>> = self.faces().iter().map(|f| ring_polygon(f)).collect();
        let clip = !old_polys.is_empty();
        let in_old = |q: P2| old_polys.iter().any(|pl| in_polygon(pl, q));
        // The points just either side of a segment's middle.
        let sides = |s: &Seg| {
            let (m, n) = (s.mid(), scale(left(unit(sub(s.b, s.a))), 2e-3));
            (add(m, n), sub(m, n))
        };
        let mut all = self.segments.clone();
        all.extend_from_slice(band);
        let norm = topo::normalize(&all);
        let on_band = |s: &Seg| band.iter().any(|b| b.distance_to(s.mid()) <= 1e-3);
        self.segments = norm
            .into_iter()
            .filter(|s| {
                let (l, r) = sides(s);
                if on_band(s) {
                    // The band's sides and caps: only inside the parcels.
                    !clip || in_old(l) || in_old(r)
                } else if in_polygon(&poly, s.mid()) {
                    // Inside the band: a lot line between two parcels goes;
                    // the parcels' outer edge stays (it bounds the band).
                    clip && !(in_old(l) && in_old(r))
                } else {
                    true
                }
            })
            .collect();
        // A parcel whose seed falls in the band moves to its biggest piece
        // outside it (none: it goes).
        let faces = self.faces();
        for q in &mut self.parcels {
            if !in_polygon(&poly, q.seed) {
                continue;
            }
            let Some(old) = before.iter().find(|s| s.parcel.number == q.number) else { continue };
            let old_poly = ring_polygon(&old.ring);
            let best = faces
                .iter()
                .map(|f| (ring_area(f), interior_point(f)))
                .filter(|(_, ip)| !in_polygon(&poly, *ip) && in_polygon(&old_poly, *ip))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, ip)) = best {
                q.seed = ip;
            }
        }
        // The band's faces, largest first.
        let mut rows: Vec<(f64, P2)> = faces.iter().map(|f| (ring_area(f), interior_point(f))).filter(|(_, ip)| in_polygon(&poly, *ip) && (!clip || in_old(*ip))).collect();
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        if rows.is_empty() {
            *self = saved;
            return Err(if clip {
                format!("The right of way overlaps none of the parcels of site '{}': lay it across them, or use another site", self.name)
            } else {
                "The right of way encloses no area".into()
            });
        }
        let name = p.name.clone();
        for (k, (_, ip)) in rows.iter().enumerate() {
            let mut q = p.clone();
            q.seed = *ip;
            q.number = self.next_number();
            if k > 0 {
                q.name = name.as_ref().map(|n| format!("{n} ({})", k + 1));
            }
            self.parcels.push(q);
        }
        Ok(self.resolve())
    }

    /// Remove the segment nearest `q` (within `tol`), then re-face.
    pub fn delete_segment_at(&mut self, q: P2, tol: f64) -> Result<(Seg, Resolved), String> {
        let (i, d) = self
            .segments
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.distance_to(q)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or_else(|| format!("Site '{}' has no segments.", self.name))?;
        if d > tol {
            return Err(format!("No segment of site '{}' within {tol} m of {:.3}, {:.3} (nearest {d:.3} m).", self.name, q[0], q[1]));
        }
        let s = self.segments.remove(i);
        self.segments = topo::normalize(&self.segments);
        Ok((s, self.resolve()))
    }

    /// Move the node at `from` (within `tol`) to `to`: every segment ending
    /// there follows (an arc keeps its bulge), so the parcels sharing it
    /// all change. Seeds of parcels are kept inside their faces.
    pub fn move_node(&mut self, from: P2, to: P2, tol: f64) -> Result<usize, String> {
        let node = self
            .segments
            .iter()
            .flat_map(|s| [s.a, s.b])
            .min_by(|a, b| dist(*a, from).total_cmp(&dist(*b, from)))
            .filter(|n| dist(*n, from) <= tol)
            .ok_or_else(|| format!("No segment end of site '{}' within {tol} m of {:.3}, {:.3}.", self.name, from[0], from[1]))?;
        let before: Vec<(u32, Vec<Seg>)> = self.shapes().into_iter().map(|s| (s.parcel.number, s.ring)).collect();
        let mut n = 0;
        for s in &mut self.segments {
            if same(s.a, node) {
                s.a = to;
                n += 1;
            }
            if same(s.b, node) {
                s.b = to;
                n += 1;
            }
        }
        self.segments = topo::normalize(&self.segments);
        // Seeds follow their faces: a seed now outside its moved face goes
        // to the new face's inside point.
        let faces = self.faces();
        for (num, old) in before {
            let Some(p) = self.parcels.iter_mut().find(|p| p.number == num) else { continue };
            let still = faces.iter().any(|f| in_ring(f, p.seed) && (ring_area(f) - ring_area(&old)).abs() < 0.5 * ring_area(&old).abs() + 1.0);
            if !still {
                let c = ring_centroid(&old);
                if let Some(f) = faces.iter().min_by(|a, b| dist(ring_centroid(a), c).total_cmp(&dist(ring_centroid(b), c))) {
                    p.seed = interior_point(f);
                }
            }
        }
        self.resolve();
        Ok(n)
    }

    /// Merge parcel `b` into `a`: the segments they share go.
    pub fn merge(&mut self, a: u32, b: u32) -> Result<usize, String> {
        if a == b {
            return Err("Give two different parcels.".into());
        }
        let (sa, sb) = (self.shape(a).ok_or(format!("No parcel {a}"))?, self.shape(b).ok_or(format!("No parcel {b}"))?);
        let shared = |s: &Seg| sa.ring.iter().any(|x| x.distance_to(s.mid()) <= 1e-3) && sb.ring.iter().any(|x| x.distance_to(s.mid()) <= 1e-3);
        let before = self.segments.len();
        self.segments.retain(|s| !shared(s));
        let gone = before - self.segments.len();
        if gone == 0 {
            return Err(format!("Parcels {a} and {b} share no segment."));
        }
        self.segments = topo::normalize(&self.segments);
        self.parcels.retain(|p| p.number != b);
        self.resolve();
        Ok(gone)
    }

    /// Renumber `order` (all lots by number when empty) from `start` by
    /// `step`; the other parcels keep theirs (a clash is refused).
    pub fn renumber(&mut self, order: &[u32], start: u32, step: u32) -> Result<Vec<(u32, u32)>, String> {
        let list: Vec<u32> = if order.is_empty() { self.parcels.iter().filter(|p| p.kind == Kind::Lot).map(|p| p.number).collect() } else { order.to_vec() };
        for n in &list {
            if self.parcel(*n).is_none() {
                return Err(format!("Site '{}' has no parcel {n}.", self.name));
            }
        }
        let map: Vec<(u32, u32)> = list.iter().enumerate().map(|(k, n)| (*n, start + step * k as u32)).collect();
        for p in &self.parcels {
            if !list.contains(&p.number) && map.iter().any(|(_, new)| *new == p.number) {
                return Err(format!("Number {} is held by parcel '{}', which is not renumbered.", p.number, p.display_name()));
            }
        }
        for p in &mut self.parcels {
            if let Some((_, new)) = map.iter().find(|(old, _)| *old == p.number) {
                p.number = *new;
            }
        }
        self.parcels.sort_by_key(|p| p.number);
        Ok(map)
    }

    /// Delete parcel `n` and the segments only it uses (shared ones stay).
    pub fn delete_parcel(&mut self, n: u32) -> Result<usize, String> {
        let shape = self.shape(n);
        self.parcels.retain(|p| p.number != n);
        let mut gone = 0;
        if let Some(sh) = shape {
            let others: Vec<Shape> = self.shapes();
            let mine = |s: &Seg| sh.ring.iter().any(|x| x.distance_to(s.mid()) <= 1e-3);
            let shared = |s: &Seg| others.iter().any(|o| o.ring.iter().any(|x| x.distance_to(s.mid()) <= 1e-3));
            let before = self.segments.len();
            self.segments.retain(|s| !mine(s) || shared(s));
            gone = before - self.segments.len();
            self.segments = topo::normalize(&self.segments);
        }
        self.resolve();
        // A face left by shared segments alone would come back as a new
        // parcel: only lose it if it has no segments of its own.
        Ok(gone)
    }

    /// The right-of-way parcels' boundaries.
    pub fn row_rings(&self) -> Vec<Vec<Seg>> {
        self.shapes().into_iter().filter(|s| s.parcel.kind == Kind::Row).map(|s| s.ring).collect()
    }

    /// Lowest and highest corner of the segments.
    pub fn extents(&self) -> Option<(P2, P2)> {
        self.segments.iter().map(Seg::bbox).reduce(|(l1, h1), (l2, h2)| ([l1[0].min(l2[0]), l1[1].min(l2[1])], [h1[0].max(h2[0]), h1[1].max(h2[1])]))
    }

    /// Each edge that bounds a face, once: (segment, kind tag `L<n>` or
    /// `C<n>`), lines and curves numbered in parcel order then boundary
    /// order (Civil 3D's table tags).
    pub fn tags(&self) -> Vec<(Seg, String)> {
        let mut out: Vec<(Seg, String)> = Vec::new();
        let (mut l, mut c) = (0, 0);
        for sh in self.shapes() {
            for s in &sh.ring {
                if out.iter().any(|(x, _)| same(x.mid(), s.mid())) {
                    continue;
                }
                let tag = if s.is_arc() {
                    c += 1;
                    format!("C{c}")
                } else {
                    l += 1;
                    format!("L{l}")
                };
                out.push((*s, tag));
            }
        }
        out
    }
}

/// Is `s` along a right-of-way boundary of `rows`?
pub fn on_rows(rows: &[Vec<Seg>], s: &Seg) -> bool {
    rows.iter().any(|r| r.iter().any(|x| x.distance_to(s.mid()) <= 1e-3 && x.distance_to(s.a) <= 1e-3 && x.distance_to(s.b) <= 1e-3))
}

/// Is `s` along alignment `a`: its middle beside it within `max_off` and
/// its chord within 20° of the alignment's direction there?
pub fn along_alignment(a: &crate::alignment::Alignment, s: &Seg, max_off: f64) -> bool {
    let m = s.mid();
    let Some((sta, off)) = a.station_offset(crate::Point::new(m[1], m[0])) else { return false };
    if off.abs() > max_off {
        return false;
    }
    let Ok((_, az)) = a.direction_at_station(sta) else { return false };
    let d = from_azimuth(az);
    let c = unit(sub(s.b, s.a));
    dot(d, c).abs() >= 20f64.to_radians().cos()
}

/// The frontage of `ring`: the longest run of consecutive segments that
/// `front` accepts (around the ring), in ring order.
pub fn frontage(ring: &[Seg], front: &dyn Fn(&Seg) -> bool) -> Vec<Seg> {
    let n = ring.len();
    let ok: Vec<bool> = ring.iter().map(front).collect();
    if ok.iter().all(|b| *b) {
        return ring.to_vec();
    }
    let mut best: Vec<Seg> = Vec::new();
    for start in 0..n {
        if !ok[start] || ok[(start + n - 1) % n] {
            continue;
        }
        let mut run = Vec::new();
        let mut k = start;
        while ok[k % n] && run.len() < n {
            run.push(ring[k % n]);
            k += 1;
        }
        if ring_perimeter(&run) > ring_perimeter(&best) {
            best = run;
        }
    }
    best
}

/// The frontage of `ring` beside alignment `a`: segments along it no
/// further than the nearest one plus 1 m.
pub fn frontage_on_alignment(a: &crate::alignment::Alignment, ring: &[Seg]) -> Vec<Seg> {
    let near = ring
        .iter()
        .filter_map(|s| {
            let m = s.mid();
            a.station_offset(crate::Point::new(m[1], m[0])).map(|(_, o)| o.abs())
        })
        .fold(f64::INFINITY, f64::min);
    if !near.is_finite() {
        return Vec::new();
    }
    frontage(ring, &|s| along_alignment(a, s, near + 1.0))
}

/// A right of way along alignment `a` from internal station `s0` to `s1`:
/// `left` m to the left and `right` m to the right, ends square to the
/// alignment. Curves are arcs, spirals chords of at most 2 m.
pub fn row_band(a: &crate::alignment::Alignment, left: f64, right: f64, s0: f64, s1: f64) -> Result<Vec<Seg>, String> {
    if !(left >= 0.0 && right >= 0.0 && left + right > 0.0) {
        return Err("the right of way needs LEFT= and RIGHT= of 0 or more, one above 0".into());
    }
    let side = |off: f64| -> Result<Vec<Seg>, String> {
        let mut out = Vec::new();
        for e in &a.elements {
            let e0 = a.station_to_internal(e.sta_start());
            let (lo, hi) = (e0.max(s0), (e0 + e.length()).min(s1));
            if hi - lo < 1e-6 {
                continue;
            }
            let at = |s: f64| -> Result<P2, String> {
                let (p, n) = e.orthogonal(s - e0, crate::alignment::Side::Right).map_err(|x| x.to_string())?;
                Ok([p.e + n.e * off, p.n + n.n * off])
            };
            match e {
                crate::alignment::Element::Line(_) => out.push(Seg::line(at(lo)?, at(hi)?)),
                crate::alignment::Element::Curve(_) => out.push(Seg::through(at(lo)?, at((lo + hi) / 2.0)?, at(hi)?)),
                _ => {
                    let k = ((hi - lo) / 2.0).ceil().max(1.0) as usize;
                    for i in 0..k {
                        out.push(Seg::line(at(lo + (hi - lo) * i as f64 / k as f64)?, at(lo + (hi - lo) * (i + 1) as f64 / k as f64)?));
                    }
                }
            }
        }
        Ok(out)
    };
    let r = side(right)?;
    let l = side(-left)?;
    if r.is_empty() || l.is_empty() {
        return Err("the station range holds none of the alignment".into());
    }
    // Counter-clockwise: right side forward, end cap, left side back, start cap.
    let mut ring = r.clone();
    ring.push(Seg::line(r.last().expect("one").b, l.last().expect("one").b));
    ring.extend(l.iter().rev().map(Seg::reversed));
    ring.push(Seg::line(l[0].a, r[0].a));
    ring.retain(|s| s.length() > SNAP);
    if ring_area(&ring) < 0.0 {
        ring = ring.iter().rev().map(Seg::reversed).collect();
    }
    Ok(ring)
}

// ── Storage ─────────────────────────────────────────────────────────────

/// `<project>/parcels`.
pub fn root(dir: &Path) -> PathBuf {
    dir.join("parcels")
}

/// `parcels/<site>/site.json`.
pub fn path(dir: &Path, site: &str) -> PathBuf {
    root(dir).join(crate::names::file_stem(site)).join("site.json")
}

/// Every site, by name. Unreadable files are skipped.
pub fn sites(dir: &Path) -> Vec<Site> {
    let mut out = Vec::new();
    for d in crate::names::sorted_paths(&root(dir)) {
        if !d.is_dir() || d.file_name().is_some_and(|n| n == "deleted") {
            continue;
        }
        if let Some(s) = std::fs::read_to_string(d.join("site.json")).ok().and_then(|t| serde_json::from_str::<Site>(&t).ok()) {
            out.push(s);
        }
    }
    out
}

/// The site `name` means (typed: `_` for a space); bare, the only one.
pub fn find_site(dir: &Path, name: &str) -> Result<Site, String> {
    let mut list = sites(dir);
    let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
    if name.trim().is_empty() {
        return match list.len() {
            1 => Ok(list.remove(0)),
            0 => Err("The project has no parcels (make them with RD_PARCEL).".into()),
            _ => Err(format!("Name the site with SITE= (sites: {}).", names.join(", "))),
        };
    }
    match crate::names::find_named(&names, name.trim()) {
        Some(i) => Ok(list.swap_remove(i)),
        None => Err(format!("No site named '{}' (sites: {})", name.trim(), if names.is_empty() { "none".to_owned() } else { names.join(", ") })),
    }
}

/// The site `name`, or a new empty one.
pub fn site_or_new(dir: &Path, name: &str) -> Site {
    let n = if name.trim().is_empty() { DEFAULT_SITE } else { name.trim() };
    find_site(dir, n).unwrap_or_else(|_| Site::new(n))
}

pub fn save(dir: &Path, s: &Site) -> Result<(), String> {
    if s.name.trim().is_empty() {
        return Err("a site needs a name".into());
    }
    crate::names::check_file_free(&path(dir, &s.name), &s.name, "site")?;
    crate::project::write_json(&path(dir, &s.name), s)
}

/// Delete a site: its folder moves to `parcels/deleted/`.
pub fn delete_site(dir: &Path, name: &str) -> Result<(), String> {
    let from = root(dir).join(crate::names::file_stem(name));
    let bin = root(dir).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let mut to = bin.join(crate::names::file_stem(name));
    let mut k = 1;
    while to.exists() {
        k += 1;
        to = bin.join(format!("{} {k}", crate::names::file_stem(name)));
    }
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

#[cfg(test)]
mod tests;
