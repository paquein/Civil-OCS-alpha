// SPDX-License-Identifier: LGPL-2.1-or-later
//! The composer's shape, drag and measure tools (Subassembly tab).
//!
//! - Shapes: make one from a ring of points or from the closed loop of
//!   links around a place, name it, code it (the code is its quantity
//!   material; `corridor.rs` sums shape areas by material), add or take out
//!   a point, delete it.
//! - Moving a point to a place: the rule keeps its type and its numbers
//!   follow. A value that follows a Subassembly Parameter or an expression
//!   is never changed silently.
//! - A measure between two places.
//!
//! As in `point_edit.rs`, every edit returns a changed copy and a refused
//! edit changes nothing. The rule conversions are those of `rule_edit.rs`
//! (Road's rules, Hakan Seven's FreeCAD Road workbench).

use super::{Bones, ParamValue, PointEdit, RuleKind, RuleTemplate, ShapeTemplate, Subassembly, MERGE_TOLERANCE};
use crate::corridor::ORIGIN;
use crate::{err, Result};

/// The signed area of a closed outline (shoelace): positive when it runs
/// counter-clockwise with y up.
pub fn polygon_area(outline: &[(f64, f64)]) -> f64 {
    let n = outline.len();
    (0..n).map(|i| outline[i].0 * outline[(i + 1) % n].1 - outline[(i + 1) % n].0 * outline[i].1).sum::<f64>() / 2.0
}

/// Whether `at` is inside the closed outline (even-odd).
pub fn point_in_polygon(outline: &[(f64, f64)], at: (f64, f64)) -> bool {
    let n = outline.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        if (a.1 > at.1) != (b.1 > at.1) && at.0 < (b.0 - a.0) * (at.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
    }
    inside
}

fn cross(o: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

/// The outline cut into triangles (ear clipping), as indices into it, so a
/// hollow-cornered shape (an L, a curb) fills right. An outline that
/// crosses itself gives the triangles found before the cut stuck.
pub fn triangulate(outline: &[(f64, f64)]) -> Vec<[usize; 3]> {
    let mut left: Vec<usize> = (0..outline.len()).collect();
    if polygon_area(outline) < 0.0 {
        left.reverse();
    }
    let mut out = Vec::new();
    while left.len() > 3 {
        let n = left.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (outline[left[(i + n - 1) % n]], outline[left[i]], outline[left[(i + 1) % n]]);
            cross(a, b, c) > 0.0
                && !left.iter().any(|&k| {
                    let p = outline[k];
                    p != a && p != b && p != c && cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
                })
        });
        // No ear: flat or crossing. Take out a flat corner, else stop.
        let Some(i) = ear.or_else(|| {
            (0..n).find(|&i| cross(outline[left[(i + n - 1) % n]], outline[left[i]], outline[left[(i + 1) % n]]).abs() <= 1e-12)
        }) else {
            break;
        };
        if ear.is_some() {
            out.push([left[(i + n - 1) % n], left[i], left[(i + 1) % n]]);
        }
        left.remove(i);
    }
    if let [a, b, c] = left[..] {
        out.push([a, b, c]);
    }
    out
}

/// What lies between two places of a piece (x outwards, y up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measure {
    pub dx: f64,
    pub dy: f64,
    pub distance: f64,
    /// Rise over run, in percent; `None` straight up or down.
    pub slope: Option<f64>,
    /// From the x axis, counter-clockwise, in degrees (-180 to 180).
    pub angle: f64,
}

impl Measure {
    pub fn between(from: (f64, f64), to: (f64, f64)) -> Self {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let slope = (dx.abs() > MERGE_TOLERANCE).then(|| dy / dx * 100.0);
        let angle = if dx.hypot(dy) <= MERGE_TOLERANCE { 0.0 } else { dy.atan2(dx).to_degrees() };
        Self { dx, dy, distance: dx.hypot(dy), slope, angle }
    }

    /// One line for the window.
    pub fn text(&self) -> String {
        let slope = match self.slope {
            Some(slope) => format!("{slope:.2}%"),
            None => "vertical".to_owned(),
        };
        format!(
            "\u{394}X {:.3}  \u{394}Y {:.3}  distance {:.3}  slope {slope}  angle {:.2}\u{b0}",
            self.dx, self.dy, self.distance, self.angle
        )
    }
}

/// A piece after a point was moved to a place.
#[derive(Debug, Clone, PartialEq)]
pub struct PointMove {
    pub sub: Subassembly,
    /// Where the point is now.
    pub at: (f64, f64),
    /// The fields that followed a name and are numbers now (an unbinding
    /// move only): "ΔX (Width)".
    pub unbound: Vec<String>,
    /// Why the point went only part of the way: a field follows a name, so
    /// only the other one moved.
    pub limited: Option<String>,
}

/// A value that follows a parameter or an expression (not a number, and not
/// a number written as text).
fn bound(value: &ParamValue) -> Option<&str> {
    match value {
        ParamValue::Name(text) if text.trim().parse::<f64>().is_err() => Some(text.trim()),
        _ => None,
    }
}

impl Subassembly {
    /// The first `S<n>` no shape has (ignoring case).
    pub fn free_shape_name(&self) -> String {
        (1..)
            .map(|n| format!("S{n}"))
            .find(|candidate| !self.shapes.iter().any(|s| s.name.eq_ignore_ascii_case(candidate)))
            .expect("a free number")
    }

    fn shape_index(&self, number: usize) -> Result<usize> {
        match number.checked_sub(1).filter(|i| *i < self.shapes.len()) {
            Some(index) => Ok(index),
            None => err(format!("Subassembly '{}' has no shape {number}", self.name)),
        }
    }

    fn checked_ring(&self, what: &str, points: &[String]) -> Result<Vec<String>> {
        let mut ring: Vec<String> = points.to_vec();
        if ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        if ring.len() < 3 {
            return err(format!("{what} needs at least three points"));
        }
        for (i, name) in ring.iter().enumerate() {
            if name != ORIGIN && !self.points.iter().any(|p| &p.name == name) {
                return err(format!("{what} uses an unknown point '{name}'"));
            }
            if ring[..i].contains(name) {
                return err(format!("{what} goes through point '{name}' twice"));
            }
        }
        if let Ok(bones) = self.bones() {
            let placed: Vec<(f64, f64)> = ring.iter().filter_map(|name| bones.get(name)).collect();
            if placed.len() == ring.len() && polygon_area(&placed).abs() <= MERGE_TOLERANCE * MERGE_TOLERANCE {
                return err(format!("{what} has no area: its points are on one line"));
            }
        }
        Ok(ring)
    }

    /// A new shape through `points` in order (the origin is `Origin`; a
    /// last point equal to the first is the closing click and is dropped),
    /// last in the file. `name`: `None` takes the first free `S<n>`.
    pub fn add_shape(&self, name: Option<&str>, code: Option<&str>, points: &[String]) -> Result<PointEdit> {
        let name = name.map(|n| n.trim().to_owned()).unwrap_or_else(|| self.free_shape_name());
        if name.is_empty() {
            return err("A shape name is empty");
        }
        if self.shapes.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
            return err(format!("Shape name '{name}' is used twice"));
        }
        let code = match code.map(str::trim) {
            Some("") => return err(format!("Shape '{name}' has an empty code")),
            other => other.map(str::to_owned),
        };
        let points = self.checked_ring(&format!("Shape '{name}'"), points)?;
        let mut sub = self.clone();
        sub.shapes.push(ShapeTemplate { rme: Vec::new(), name, code, points, look: None });
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// The closed loop of links around `at` (the smallest one), as the ring
    /// of points a shape goes through. Points placed on one spot (a point
    /// on the origin) count as one corner; links that cross without a point
    /// are not split.
    pub fn loop_around(&self, at: (f64, f64)) -> Result<Vec<String>> {
        let bones = self.bones()?;
        // Corners: places, each named by the first link end found there.
        let mut nodes: Vec<(String, (f64, f64))> = Vec::new();
        let mut node = |name: &str| -> Option<usize> {
            let place = bones.get(name)?;
            let near = |p: &(f64, f64)| (p.0 - place.0).abs() <= MERGE_TOLERANCE && (p.1 - place.1).abs() <= MERGE_TOLERANCE;
            Some(nodes.iter().position(|(_, p)| near(p)).unwrap_or_else(|| {
                nodes.push((name.to_owned(), place));
                nodes.len() - 1
            }))
        };
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for (from, to, _) in &bones.links {
            let (Some(a), Some(b)) = (node(from), node(to)) else { continue };
            if a != b && !edges.contains(&(a, b)) && !edges.contains(&(b, a)) {
                edges.push((a, b));
            }
        }
        // Dead ends are on no loop.
        loop {
            let degree = |n: usize| edges.iter().filter(|(a, b)| *a == n || *b == n).count();
            let before = edges.len();
            let dead: Vec<usize> = (0..nodes.len()).filter(|n| degree(*n) == 1).collect();
            edges.retain(|(a, b)| !dead.contains(a) && !dead.contains(b));
            if edges.len() == before {
                break;
            }
        }
        // Each corner's neighbours, counter-clockwise.
        let angle = |a: usize, b: usize| (nodes[b].1 .1 - nodes[a].1 .1).atan2(nodes[b].1 .0 - nodes[a].1 .0);
        let around: Vec<Vec<usize>> = (0..nodes.len())
            .map(|n| {
                let mut next: Vec<usize> =
                    edges.iter().filter_map(|(a, b)| if *a == n { Some(*b) } else if *b == n { Some(*a) } else { None }).collect();
                next.sort_by(|p, q| angle(n, *p).total_cmp(&angle(n, *q)));
                next
            })
            .collect();
        // Walk every face keeping it on the left: inner faces come out
        // counter-clockwise (a positive area), the outside clockwise.
        let mut walked: Vec<(usize, usize)> = Vec::new();
        let mut best: Option<(f64, Vec<usize>)> = None;
        for &(a, b) in edges.iter().flat_map(|(a, b)| [(*a, *b), (*b, *a)]).collect::<Vec<_>>().iter() {
            if walked.contains(&(a, b)) {
                continue;
            }
            let mut face = vec![a];
            let (mut u, mut v) = (a, b);
            for _ in 0..=2 * edges.len() {
                walked.push((u, v));
                let next = &around[v];
                let Some(back) = next.iter().position(|n| *n == u) else { break };
                let w = next[(back + next.len() - 1) % next.len()];
                (u, v) = (v, w);
                if (u, v) == (a, b) {
                    break;
                }
                face.push(u);
            }
            let outline: Vec<(f64, f64)> = face.iter().map(|n| nodes[*n].1).collect();
            let area = polygon_area(&outline);
            if area > MERGE_TOLERANCE * MERGE_TOLERANCE && point_in_polygon(&outline, at) && best.as_ref().is_none_or(|(least, _)| area < *least) {
                best = Some((area, face));
            }
        }
        match best {
            Some((_, face)) => Ok(face.into_iter().map(|n| nodes[n].0.clone()).collect()),
            None => err("No closed loop of links goes around that place. Close the outline with Add link, or click the shape's points in order."),
        }
    }

    /// Where the shape's points are placed, in order; `None` when one has
    /// no place without a ground.
    pub fn shape_outline(&self, bones: &Bones, number: usize) -> Option<Vec<(f64, f64)>> {
        let shape = self.shapes.get(number.checked_sub(1)?)?;
        shape.points.iter().map(|name| bones.get(name)).collect()
    }

    /// The shape under `at` (its number, from 1): the smallest one that
    /// holds the place.
    pub fn shape_at(&self, bones: &Bones, at: (f64, f64)) -> Option<usize> {
        (1..=self.shapes.len())
            .filter_map(|number| {
                let outline = self.shape_outline(bones, number)?;
                point_in_polygon(&outline, at).then(|| (polygon_area(&outline).abs(), number))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, number)| number)
    }

    /// Give shape `number` another name and code (`None`: no code, so its
    /// name is its material).
    pub fn set_shape(&self, number: usize, name: &str, code: Option<&str>) -> Result<PointEdit> {
        let index = self.shape_index(number)?;
        let name = name.trim();
        if name.is_empty() {
            return err("A shape name is empty");
        }
        if self.shapes.iter().enumerate().any(|(i, s)| i != index && s.name.eq_ignore_ascii_case(name)) {
            return err(format!("Shape name '{name}' is used twice"));
        }
        let code = match code.map(str::trim) {
            Some("") => return err(format!("Shape '{name}' has an empty code")),
            other => other.map(str::to_owned),
        };
        let mut sub = self.clone();
        sub.shapes[index].name = name.to_owned();
        sub.shapes[index].code = code;
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// Give shape `number` a colour and fill for section views and plan
    /// hatches (F3.4), or none (its material's colour, solid). A colour is
    /// an ACI index 1 to 255; a fill is one of
    /// [`crate::corridor::SHAPE_PATTERNS`] or none for solid.
    pub fn set_shape_look(&self, number: usize, look: Option<crate::corridor::ShapeLook>) -> Result<PointEdit> {
        let index = self.shape_index(number)?;
        if let Some(l) = &look {
            if !(1..=255).contains(&l.color) {
                return err(format!("Colour {} is not an ACI colour (1 to 255)", l.color));
            }
            if let Some(p) = &l.pattern {
                if !crate::corridor::SHAPE_PATTERNS.iter().any(|q| q.eq_ignore_ascii_case(p)) {
                    return err(format!("Fill '{p}' is not one of {}", crate::corridor::SHAPE_PATTERNS.join(", ")));
                }
            }
        }
        let mut sub = self.clone();
        sub.shapes[index].look = look;
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// Give shape `number`, link `number` (both from 1) or point `name` its
    /// RME codes (SPEC F5): the estimate items the corridor measures it
    /// for. Free text; blanks and repeats are dropped, none clears them.
    pub fn set_rme(&self, kind: crate::corridor::RmeKind, number: usize, name: &str, codes: &[String]) -> Result<PointEdit> {
        use crate::corridor::RmeKind;
        let codes = super::clean_rme_codes(codes);
        let mut sub = self.clone();
        match kind {
            RmeKind::Shape => {
                let index = self.shape_index(number)?;
                sub.shapes[index].rme = codes;
            }
            RmeKind::Link => match number.checked_sub(1).and_then(|i| sub.links.get_mut(i)) {
                Some(link) => link.rme = codes,
                None => return err(format!("Subassembly '{}' has no link {number}", self.name)),
            },
            RmeKind::Point => match sub.points.iter_mut().find(|p| p.name == name) {
                Some(point) => point.rme = codes,
                None => return err(format!("Subassembly '{}' has no point '{name}'", self.name)),
            },
        }
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// The per-metre rates of a coded element as the bones place it, for
    /// the composer: `0.325 m³/m · 6.50 m²/m · 0.050 m thick`. `None` when
    /// it has no place without a ground.
    pub fn rme_rate(&self, bones: &Bones, kind: crate::corridor::RmeKind, number: usize, name: &str) -> Option<String> {
        use crate::corridor::{PlacedRme, RmeKind};
        let pts: Vec<(f64, f64)> = match kind {
            RmeKind::Shape => self.shape_outline(bones, number)?,
            RmeKind::Link => {
                let link = self.links.get(number.checked_sub(1)?)?;
                vec![bones.get(&link.from)?, bones.get(&link.to)?]
            }
            RmeKind::Point => vec![bones.get(name)?],
        };
        Some(PlacedRme::measured(kind, &pts)?.rate_text())
    }

    /// Put `point` into shape `number`'s outline, between the two
    /// neighbours where the outline grows least (after the last point when
    /// the places are not known).
    pub fn shape_add_point(&self, number: usize, point: &str) -> Result<PointEdit> {
        let index = self.shape_index(number)?;
        let shape = &self.shapes[index];
        if shape.points.iter().any(|p| p == point) {
            return err(format!("Shape '{}' already goes through point '{point}'", shape.name));
        }
        let n = shape.points.len();
        let mut slot = n;
        if let Ok(bones) = self.bones() {
            if let (Some(outline), Some(p)) = (self.shape_outline(&bones, number), bones.get(point)) {
                let d = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
                let grows = |i: usize| d(outline[i], p) + d(p, outline[(i + 1) % n]) - d(outline[i], outline[(i + 1) % n]);
                slot = (0..n).min_by(|a, b| grows(*a).total_cmp(&grows(*b))).map_or(n, |i| i + 1);
            }
        }
        let mut ring = shape.points.clone();
        ring.insert(slot, point.to_owned());
        let ring = self.checked_ring(&format!("Shape '{}'", shape.name), &ring)?;
        let mut sub = self.clone();
        sub.shapes[index].points = ring;
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// Take `point` out of shape `number`'s outline; a shape keeps at least
    /// three points.
    pub fn shape_remove_point(&self, number: usize, point: &str) -> Result<PointEdit> {
        let index = self.shape_index(number)?;
        let shape = &self.shapes[index];
        if !shape.points.iter().any(|p| p == point) {
            return err(format!("Shape '{}' does not go through point '{point}'", shape.name));
        }
        let ring: Vec<String> = shape.points.iter().filter(|p| *p != point).cloned().collect();
        if ring.len() < 3 {
            return err(format!("Shape '{}' needs at least three points: delete the shape instead", shape.name));
        }
        let ring = self.checked_ring(&format!("Shape '{}'", shape.name), &ring)?;
        let mut sub = self.clone();
        sub.shapes[index].points = ring;
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// [`Self::delete_items`] with shapes (by number, from 1) removed in
    /// the same go.
    pub fn delete_selection(&self, points: &[String], links: &[usize], shapes: &[usize]) -> Result<PointEdit> {
        for number in shapes {
            self.shape_index(*number)?;
        }
        let mut sub = self.clone();
        let mut number = 0;
        sub.shapes.retain(|_| {
            number += 1;
            !shapes.contains(&number)
        });
        if points.is_empty() && links.is_empty() {
            return Ok(PointEdit { sub, notes: Vec::new(), added: None });
        }
        sub.delete_items(points, links)
    }

    /// The points that move with `point`: it and every point started from
    /// it, directly or through others.
    fn moved_with<'a>(&'a self, point: &'a str) -> Vec<&'a str> {
        let mut out = vec![point];
        for p in &self.points {
            if p.from.as_deref().is_some_and(|from| out.contains(&from)) && !out.contains(&p.name.as_str()) {
                out.push(&p.name);
            }
        }
        out
    }

    /// Where a drag of `point` to `at` lands: on another point (or the
    /// origin) within `tolerance`, whose name is returned, else rounded to
    /// `grid` (0 is off). Points that move with the dragged one are not
    /// snapped to.
    pub fn drag_snap(&self, bones: &Bones, point: &str, at: (f64, f64), tolerance: f64, grid: f64) -> ((f64, f64), Option<String>) {
        let moving = self.moved_with(point);
        let near = bones
            .points
            .iter()
            .filter(|(name, ..)| !moving.contains(&name.as_str()))
            .map(|(name, x, y)| ((x - at.0).hypot(y - at.1), name, (*x, *y)))
            .filter(|(d, ..)| *d <= tolerance)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, name, place)) = near {
            return (place, Some(name.clone()));
        }
        if grid > 0.0 && grid.is_finite() {
            return (((at.0 / grid).round() * grid, (at.1 / grid).round() * grid), None);
        }
        (at, None)
    }

    /// Move `point` to (`x`, `y`) (outwards, up; the bones' coordinates):
    /// its rule keeps its type and start, and its numbers follow. Points
    /// started from it go with it.
    ///
    /// A value that follows a Subassembly Parameter or an expression is not
    /// changed: the move then goes only as far as the other value allows
    /// (sideways or up and down, [`PointMove::limited`]), and is refused,
    /// naming the field, when that cannot be done either. With `unbind`
    /// such a value becomes a number instead ([`PointMove::unbound`]).
    ///
    /// Refused too: a point the ground places, and a place the rule's type
    /// cannot reach (a width of 0, a depth off to the side goes straight
    /// down instead).
    pub fn move_point(&self, point: &str, x: f64, y: f64, unbind: bool) -> Result<PointMove> {
        let Some(index) = self.points.iter().position(|p| p.name == point) else {
            return err(format!("Subassembly '{}' has no point '{point}'", self.name));
        };
        if !x.is_finite() || !y.is_finite() {
            return err("The point's new place is not a finite point");
        }
        let old = &self.points[index];
        let kind = old.rule.kind();
        if kind.needs_ground() {
            return err(format!(
                "Point '{point}' is placed by the ground ({}), so it cannot be dragged. Change its values in Properties.",
                kind.label()
            ));
        }
        if kind == RuleKind::Intersection {
            return err(format!(
                "Point '{point}' is where two lines meet (Intersection), so it cannot be dragged. Change its lines in Properties."
            ));
        }
        let bones = self.bones()?;
        let start = old.from.as_deref().unwrap_or(ORIGIN);
        let (Some((x0, y0)), Some((px, py))) = (bones.get(start), bones.get(point)) else {
            return err(format!("Point '{point}' or its start '{start}' has no fixed place without a ground, so it cannot be dragged"));
        };
        let rev = if old.reverse { -1.0 } else { 1.0 };
        let (dx, dy) = ((x - x0) * rev, (y - y0) * rev);
        let (dx_was, dy_was) = ((px - x0) * rev, (py - y0) * rev);
        let was: Vec<&ParamValue> = old.rule.values();
        let fields = kind.fields();

        // The whole move first; then, when a bound value stands in the way,
        // sideways only and up-and-down only.
        let mut blocked: Option<String> = None;
        let mut unreachable = false;
        for (step, (dx, dy)) in [(dx, dy), (dx_was, dy), (dx, dy_was)].into_iter().enumerate() {
            // A depth off to the side goes straight down instead.
            let reached = RuleTemplate::for_offset(kind, dx, dy)
                .or_else(|| (kind == RuleKind::Depth).then(|| RuleTemplate::for_offset(kind, 0.0, dy)).flatten());
            let Some(rule) = reached else {
                unreachable = true;
                // Only a bound value sends the move along one axis.
                if blocked.is_none() {
                    break;
                }
                continue;
            };
            let mut values: Vec<ParamValue> = Vec::with_capacity(was.len());
            let mut unbound: Vec<String> = Vec::new();
            let mut stopped: Option<String> = None;
            for (i, (new, was)) in rule.values().into_iter().zip(&was).enumerate() {
                let Some(text) = bound(was) else {
                    values.push(new.clone());
                    continue;
                };
                let same = match (new, self.rule_value_now(point, i)) {
                    (ParamValue::Number(v), Ok(w)) => (v - w).abs() <= 1e-9,
                    _ => false,
                };
                let field = fields.get(i).copied().unwrap_or("value");
                if same {
                    values.push((*was).clone());
                } else if unbind {
                    unbound.push(format!("{field} ({text})"));
                    values.push(new.clone());
                } else {
                    stopped = Some(format!("{field} follows '{text}'"));
                    break;
                }
            }
            if let Some(stopped) = stopped {
                blocked.get_or_insert(stopped);
                continue;
            }
            let mut sub = self.clone();
            sub.points[index].rule = old.rule.with_values(values).expect("the rule's own count");
            let Some(at) = sub.bones()?.get(point) else {
                return err(format!("Point '{point}' has no place after the move"));
            };
            let limited = (step > 0).then(|| {
                format!(
                    "{}, so the drag moves '{point}' only {}. Shift-drag turns it into a number.",
                    blocked.clone().unwrap_or_default(),
                    if step == 1 { "up and down" } else { "sideways" }
                )
            });
            return Ok(PointMove { sub, at, unbound, limited });
        }
        match blocked {
            Some(blocked) => err(format!(
                "Point '{point}': {blocked}, so a drag cannot move it. Shift-drag turns it into a number, or change it in Properties."
            )),
            None if unreachable => err(format!("Point '{point}': a {} rule cannot place it there", kind.label())),
            None => err(format!("Point '{point}' cannot be moved there")),
        }
    }
}
