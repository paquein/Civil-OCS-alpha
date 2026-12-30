// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile layout entities: the geometry behind a Land-Desktop-style profile
//! laid out from tangents and vertical curves (Civil 3D's Profile Layout
//! Tools). Civil-OCS code (not ported from Road; Road has no formula for
//! this), so the tests are hand values plus elevation and grade continuity
//! at the joins.
//!
//! Three entities, engine only (no command, nothing saved):
//!
//! * [`fixed_tangent`]: the grade line through two points.
//! * [`free_curve`]: a vertical curve at the PVI where two tangents meet, by
//!   length `L`, by `K`, or through a point (Civil 3D's Free Vertical Curve).
//! * [`floating_curve`]: a curve tangent to the entity before it and ending
//!   at a given point, by `L` or `K` (Civil 3D's Floating Vertical Curve).
//!
//! Each curve is resolved once into a PVI and a stored curve; no live
//! constraints are kept. [`pvis_from_chain`] chains entities, in travel
//! order, into the `Vec<Pvi>` a profile stores: tangents are trimmed or
//! extended to the curves beside them, and the result is checked with
//! [`Profile::build`]. At each join the next entity's start must lie on the
//! previous entity's outgoing line and their grades must match; two curves
//! may touch or leave a tangent segment between them.
//!
//! A point is `(station, elevation)`; stations rise.

use crate::profile::{plain_station, Profile, Pvi, VCurve};
use crate::{err, Result};

/// Values this near zero (m or m/m) are zero.
const EPS: f64 = 1e-9;

/// Grades closer than this (m/m) are the same: parallel tangents.
const SAME_GRADE: f64 = 1e-12;

/// Largest elevation (m) a curve's end may be off the tangent it joins.
const JOIN_ELEV_TOL: f64 = 1e-6;

/// Largest grade difference (m/m) allowed at a join.
const JOIN_GRADE_TOL: f64 = 1e-6;

fn finite(p: (f64, f64)) -> bool {
    p.0.is_finite() && p.1.is_finite()
}

/// A fixed tangent: the grade line through `p1` and `p2`, travelled from
/// `p1` to `p2`. Stations must rise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tangent {
    pub p1: (f64, f64),
    pub p2: (f64, f64),
}

impl Tangent {
    /// Rise per station (m/m).
    pub fn grade(&self) -> f64 {
        (self.p2.1 - self.p1.1) / (self.p2.0 - self.p1.0)
    }

    /// The line's elevation at `station` (on its extension if outside).
    pub fn elevation_at(&self, station: f64) -> f64 {
        self.p1.1 + self.grade() * (station - self.p1.0)
    }

    fn validate(&self) -> Result<()> {
        if !finite(self.p1) || !finite(self.p2) {
            return err("the tangent has a station or elevation that is not a finite number");
        }
        if (self.p2.0 - self.p1.0).abs() <= EPS && (self.p2.1 - self.p1.1).abs() <= EPS {
            return err("the tangent's two points are the same");
        }
        if self.p2.0 <= self.p1.0 {
            return err(format!(
                "the tangent's stations must rise: {:.3} then {:.3}",
                self.p1.0, self.p2.0
            ));
        }
        Ok(())
    }
}

/// The fixed tangent through two points.
pub fn fixed_tangent(p1: (f64, f64), p2: (f64, f64)) -> Result<Tangent> {
    let t = Tangent { p1, p2 };
    t.validate()?;
    Ok(t)
}

/// A vertical curve at a PVI, with the grades either side and its ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    /// Where the two tangents meet: (station, elevation).
    pub pvi: (f64, f64),
    /// Grade of the tangent before (m/m).
    pub g1: f64,
    /// Grade of the tangent after (m/m).
    pub g2: f64,
    /// Where the curve leaves the incoming tangent.
    pub bvc: (f64, f64),
    /// Where it joins the outgoing tangent.
    pub evc: (f64, f64),
    /// The curve as a profile PVI stores it.
    pub vcurve: VCurve,
    /// Length along the profile (m).
    pub length: f64,
}

impl Curve {
    /// The length `vcurve` implies with these grades.
    fn stored_length(&self) -> Result<f64> {
        match self.vcurve {
            VCurve::Parabola { length: Some(l), k: None } => Ok(l),
            VCurve::Parabola { length: None, k: Some(k) } => {
                Ok(k * ((self.g2 - self.g1) * 100.0).abs())
            }
            _ => err("a layout curve must be a symmetric parabola by length or K"),
        }
    }

    fn validate(&self) -> Result<()> {
        if !finite(self.pvi) || !finite(self.bvc) || !finite(self.evc) {
            return err("the curve has a station or elevation that is not a finite number");
        }
        if !(self.g1.is_finite() && self.g2.is_finite()) {
            return err("the curve has a grade that is not a finite number");
        }
        if (self.g2 - self.g1).abs() <= SAME_GRADE {
            return err("the grades either side of the curve are the same: there is no curve");
        }
        let l = self.stored_length()?;
        if !(l.is_finite() && l > EPS) {
            return err("the curve needs a length above 0");
        }
        let bvc = (self.pvi.0 - l / 2.0, self.pvi.1 - self.g1 * l / 2.0);
        let evc = (self.pvi.0 + l / 2.0, self.pvi.1 + self.g2 * l / 2.0);
        for (what, want, got) in [("start", bvc, self.bvc), ("end", evc, self.evc)] {
            if (want.0 - got.0).abs() > JOIN_ELEV_TOL || (want.1 - got.1).abs() > JOIN_ELEV_TOL {
                return err(format!(
                    "the curve's {what} does not match its grades and length: \
                     ({:.3}, {:.3}) against ({:.3}, {:.3})",
                    got.0, got.1, want.0, want.1
                ));
            }
        }
        Ok(())
    }
}

/// A layout entity, in travel order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entity {
    Tangent(Tangent),
    Curve(Curve),
}

impl From<Tangent> for Entity {
    fn from(t: Tangent) -> Self {
        Self::Tangent(t)
    }
}

impl From<Curve> for Entity {
    fn from(c: Curve) -> Self {
        Self::Curve(c)
    }
}

impl Entity {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Tangent(t) => t.validate(),
            Self::Curve(c) => c.validate(),
        }
    }

    /// The entity's end point and its flight grade there.
    fn end_state(&self) -> ((f64, f64), f64) {
        match self {
            Self::Tangent(t) => (t.p2, t.grade()),
            Self::Curve(c) => (c.evc, c.g2),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Tangent(_) => "tangent",
            Self::Curve(_) => "curve",
        }
    }
}

/// How a free curve gets its length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CurveBy {
    /// Curve length in metres.
    Length(f64),
    /// K value: length per percent of grade change.
    K(f64),
    /// A point (station, elevation) the curve passes through.
    Through((f64, f64)),
}

/// How a floating curve gets its length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloatBy {
    /// Curve length in metres.
    Length(f64),
    /// K value: length per percent of grade change.
    K(f64),
}

/// Where the grade lines of two tangents meet, or an error when they are
/// parallel.
fn intersection(a: &Tangent, b: &Tangent) -> Result<(f64, f64)> {
    let (g1, g2) = (a.grade(), b.grade());
    let den = g1 - g2;
    if den.abs() <= SAME_GRADE {
        return err("the two tangents are parallel: they have no PVI to meet at");
    }
    let s = (g1 * a.p1.0 - g2 * b.p1.0 + b.p1.1 - a.p1.1) / den;
    let z = a.elevation_at(s);
    if !(s.is_finite() && z.is_finite()) {
        return err("the PVI of the two tangents is not a finite number");
    }
    Ok((s, z))
}

/// Build a curve from its PVI, grades, stored curve and length.
fn curve_at(pvi: (f64, f64), g1: f64, g2: f64, vcurve: VCurve, length: f64) -> Result<Curve> {
    if !(pvi.0.is_finite() && pvi.1.is_finite() && g1.is_finite() && g2.is_finite()) {
        return err("the curve has a station, elevation or grade that is not a finite number");
    }
    if (g2 - g1).abs() <= SAME_GRADE {
        return err("the grades either side are the same: there is no vertical curve");
    }
    if !(length.is_finite() && length > EPS) {
        return err("the curve needs a length above 0");
    }
    let c = Curve {
        pvi,
        g1,
        g2,
        bvc: (pvi.0 - length / 2.0, pvi.1 - g1 * length / 2.0),
        evc: (pvi.0 + length / 2.0, pvi.1 + g2 * length / 2.0),
        vcurve,
        length,
    };
    if !finite(c.bvc) || !finite(c.evc) {
        return err("the curve's ends are not finite numbers");
    }
    Ok(c)
}

/// A vertical curve at the PVI where `first` and `second` meet, at their
/// lines' crossing (Civil 3D's Free Vertical Curve). Its length comes from
/// `by`; a passing point uses [`crate::profile_edit::curve_length_through`].
///
/// The two tangents are treated as infinite lines: the curve may start or
/// end beyond their stored ends, which are then extended (or trimmed) when
/// the chain is built. Parallel tangents have no PVI and are refused.
pub fn free_curve(first: &Tangent, second: &Tangent, by: CurveBy) -> Result<Curve> {
    first.validate()?;
    second.validate()?;
    let (g1, g2) = (first.grade(), second.grade());
    let pvi = intersection(first, second)?;
    let (vcurve, length) = match by {
        CurveBy::Length(l) => {
            if !(l.is_finite() && l > EPS) {
                return err("L needs a curve length above 0");
            }
            (VCurve::Parabola { length: Some(l), k: None }, l)
        }
        CurveBy::K(k) => {
            if !(k.is_finite() && k > 0.0) {
                return err("K needs a value above 0");
            }
            let l = k * ((g2 - g1) * 100.0).abs();
            (VCurve::Parabola { length: None, k: Some(k) }, l)
        }
        CurveBy::Through(pt) => {
            if !finite(pt) {
                return err("the through point is not a finite number");
            }
            let l = crate::profile_edit::curve_length_through(g1, g2, pvi, pt)?;
            if !(l.is_finite() && l > EPS) {
                return err("no curve of finite length passes through the point");
            }
            (VCurve::Parabola { length: Some(l), k: None }, l)
        }
    };
    curve_at(pvi, g1, g2, vcurve, length)
}

/// A curve tangent to the entity before it and ending at `through`: Civil
/// 3D's Floating Vertical Curve. It leaves the previous entity's outgoing
/// grade line at its BVC and its EVC is the given point; `by` gives its
/// length directly, or `K` fixes both its length and the grade change.
///
/// The tangency point floats along the previous entity's outgoing line (it
/// may lie before or after that entity's stored end). A point on the
/// previous line itself has no curve through it and is refused.
pub fn floating_curve(prev: &Entity, through: (f64, f64), by: FloatBy) -> Result<Curve> {
    prev.validate()?;
    if !finite(through) {
        return err("the through point is not a finite number");
    }
    let ((s0, z0), g1) = prev.end_state();
    // Height of the through point above the previous entity's outgoing line.
    let e = through.1 - (z0 + g1 * (through.0 - s0));
    if !e.is_finite() {
        return err("the through point is not a finite number");
    }
    if e.abs() <= EPS {
        return err("the through point is on the previous entity's line: no curve there passes through it");
    }
    let (vcurve, length) = match by {
        FloatBy::Length(l) => {
            if !(l.is_finite() && l > EPS) {
                return err("L needs a curve length above 0");
            }
            (VCurve::Parabola { length: Some(l), k: None }, l)
        }
        FloatBy::K(k) => {
            if !(k.is_finite() && k > 0.0) {
                return err("K needs a value above 0");
            }
            // e = Δg·L/2 and L = 100·K·|Δg| give |Δg| = √(|e| / (50K)).
            let dg = e.signum() * (e.abs() / (50.0 * k)).sqrt();
            let l = k * (dg * 100.0).abs();
            (VCurve::Parabola { length: None, k: Some(k) }, l)
        }
    };
    // The curve's end is the through point: e = Δg·L/2.
    let g2 = g1 + 2.0 * e / length;
    let bvc = (through.0 - length, z0 + g1 * (through.0 - length - s0));
    let pvi = (bvc.0 + length / 2.0, bvc.1 + g1 * length / 2.0);
    let c = curve_at(pvi, g1, g2, vcurve, length)?;
    // curve_at recomputes the EVC from the grades; it must be the point.
    if (c.evc.0 - through.0).abs() > JOIN_ELEV_TOL || (c.evc.1 - through.1).abs() > JOIN_ELEV_TOL {
        return err("the floating curve did not end at the through point");
    }
    Ok(c)
}

fn join_curve_start(k: usize, i: usize, t: &Tangent, c: &Curve) -> Result<()> {
    let what = format!("join between piece {k} (tangent) and piece {i} (curve)");
    let dgrade = (t.grade() - c.g1).abs();
    if dgrade > JOIN_GRADE_TOL {
        return err(format!(
            "{what}: the grades differ by {dgrade:.6} m/m ({:.3} % and {:.3} %)",
            t.grade() * 100.0,
            c.g1 * 100.0
        ));
    }
    let dz = (t.elevation_at(c.bvc.0) - c.bvc.1).abs();
    if dz > JOIN_ELEV_TOL {
        return err(format!(
            "{what}: the curve's start at station {:.3} is {dz:.4} m off the tangent",
            c.bvc.0
        ));
    }
    Ok(())
}

fn join_curve_end(k: usize, i: usize, c: &Curve, t: &Tangent) -> Result<()> {
    let what = format!("join between piece {k} (curve) and piece {i} (tangent)");
    let dgrade = (t.grade() - c.g2).abs();
    if dgrade > JOIN_GRADE_TOL {
        return err(format!(
            "{what}: the grades differ by {dgrade:.6} m/m ({:.3} % and {:.3} %)",
            c.g2 * 100.0,
            t.grade() * 100.0
        ));
    }
    let dz = (t.elevation_at(c.evc.0) - c.evc.1).abs();
    if dz > JOIN_ELEV_TOL {
        return err(format!(
            "{what}: the curve's end at station {:.3} is {dz:.4} m off the tangent",
            c.evc.0
        ));
    }
    Ok(())
}

fn join_curve_curve(k: usize, i: usize, a: &Curve, b: &Curve) -> Result<()> {
    let what = format!("join between piece {k} (curve) and piece {i} (curve)");
    let dgrade = (b.g1 - a.g2).abs();
    if dgrade > JOIN_GRADE_TOL {
        return err(format!(
            "{what}: the grades differ by {dgrade:.6} m/m ({:.3} % and {:.3} %)",
            a.g2 * 100.0,
            b.g1 * 100.0
        ));
    }
    if b.bvc.0 < a.evc.0 - JOIN_ELEV_TOL {
        return err(format!(
            "{what}: the second curve starts at station {:.3}, before the first ends at {:.3}",
            b.bvc.0, a.evc.0
        ));
    }
    let dz = (b.bvc.1 - (a.evc.1 + a.g2 * (b.bvc.0 - a.evc.0))).abs();
    if dz > JOIN_ELEV_TOL {
        return err(format!(
            "{what}: the second curve's start at station {:.3} is {dz:.4} m off the first's outgoing tangent",
            b.bvc.0
        ));
    }
    Ok(())
}

/// Turn a chain of layout entities, in travel order, into the `Vec<Pvi>` a
/// profile stores, and check that [`Profile::build`] accepts it.
///
/// The chain starts with a tangent (the first PVI can't have a curve). Each
/// curve is at its PVI; a curve at the end of the chain ends the profile at
/// its EVC. Curves are never changed. At every join the grades must match
/// and the next entity's start (a curve's BVC) must lie on the previous
/// entity's outgoing line (within [`JOIN_GRADE_TOL`] and
/// [`JOIN_ELEV_TOL`]), or the build is refused naming the join. A curve may
/// follow a curve: their BVC/EVC may touch or leave a tangent segment
/// between them. PVI stations must rise, and the profile's curves must fit
/// between their neighbours (a curve overlapping a neighbour is refused by
/// [`Profile::build`]).
pub fn pvis_from_chain(pieces: &[Entity]) -> Result<Vec<Pvi>> {
    let Some(first) = pieces.first() else {
        return err("the chain is empty: give at least one tangent");
    };
    if !matches!(first, Entity::Tangent(_)) {
        return err("the chain must start with a tangent: the first PVI can't have a curve");
    }
    let mut out: Vec<Pvi> = Vec::new();
    // The piece that made each PVI, for messages.
    let mut made: Vec<usize> = Vec::new();
    for (k, piece) in pieces.iter().enumerate() {
        let i = k + 1;
        piece
            .validate()
            .map_err(|e| crate::Error(format!("piece {i} ({}): {}", piece.label(), e.0)))?;
        match (k.checked_sub(1).map(|j| &pieces[j]), piece) {
            (None, Entity::Tangent(t)) => {
                out.push(Pvi::new(t.p1.0, t.p1.1));
                made.push(i);
            }
            (Some(Entity::Tangent(a)), Entity::Tangent(b)) => {
                let (s, z) = intersection(a, b)
                    .map_err(|e| crate::Error(format!("pieces {k} and {i}: {}", e.0)))?;
                out.push(Pvi::new(s, z));
                made.push(i);
            }
            (Some(Entity::Tangent(a)), Entity::Curve(c)) => {
                join_curve_start(k, i, a, c)?;
                out.push(Pvi { curve: Some(c.vcurve), ..Pvi::new(c.pvi.0, c.pvi.1) });
                made.push(i);
            }
            (Some(Entity::Curve(c)), Entity::Tangent(b)) => join_curve_end(k, i, c, b)?,
            (Some(Entity::Curve(a)), Entity::Curve(b)) => {
                join_curve_curve(k, i, a, b)?;
                out.push(Pvi { curve: Some(b.vcurve), ..Pvi::new(b.pvi.0, b.pvi.1) });
                made.push(i);
            }
            (None, Entity::Curve(_)) => {
                return err("the chain must start with a tangent: the first PVI can't have a curve");
            }
        }
    }
    let last_piece = pieces.len();
    match pieces.last().expect("the chain is not empty") {
        Entity::Tangent(t) => out.push(Pvi::new(t.p2.0, t.p2.1)),
        Entity::Curve(c) => out.push(Pvi::new(c.evc.0, c.evc.1)),
    }
    made.push(last_piece);
    for (w, at) in out.windows(2).zip(made.windows(2)) {
        if w[1].station <= w[0].station {
            return err(format!(
                "the PVI from piece {} at station {:.3} runs backwards: it is not after station {:.3} \
                 (piece {}), so the profile's stations would not rise",
                at[1], w[1].station, w[0].station, at[0]
            ));
        }
    }
    Profile::build(&out)
        .map_err(|e| crate::Error(format!("can't build the profile: {}", e.message(&plain_station))))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    fn at(p: (f64, f64), s: f64, z: f64) {
        close(p.0, s);
        close(p.1, z);
    }

    /// Build `pvis` and check each curve: its BVC and EVC elevations and
    /// their continuity with the tangents, and the grade just inside both
    /// ends (which must equal the neighbouring tangents' grades).
    fn check_joins(pvis: &[Pvi]) {
        let built = Profile::build(pvis).expect("the profile builds");
        for (i, p) in pvis.iter().enumerate() {
            let Some(v) = p.curve else { continue };
            assert!(i > 0 && i + 1 < pvis.len(), "a curve on an end PVI");
            let g1 = (p.elevation - pvis[i - 1].elevation) / (p.station - pvis[i - 1].station);
            let g2 = (pvis[i + 1].elevation - p.elevation) / (pvis[i + 1].station - p.station);
            let l = match v {
                VCurve::Parabola { length: Some(l), k: None } => l,
                VCurve::Parabola { length: None, k: Some(k) } => k * ((g2 - g1) * 100.0).abs(),
                other => panic!("not a parabola: {other:?}"),
            };
            let (sb, zb) = (p.station - l / 2.0, p.elevation - g1 * l / 2.0);
            let (se, ze) = (p.station + l / 2.0, p.elevation + g2 * l / 2.0);
            // Elevation continuity: the curve's ends are on the tangents.
            close(built.elevation_at(sb).unwrap(), zb);
            close(built.elevation_at(se).unwrap(), ze);
            // Grade continuity: g1 at the BVC, g2 at the EVC.
            close(built.grade_at(sb).unwrap(), g1);
            close(built.grade_at(se).unwrap(), g2);
            // And just outside, where the profile goes on (a curve that ends
            // at the profile's end has nothing beyond). The grade there may
            // already be inside a touching neighbouring curve, so it is held
            // to 1e-5 m/m rather than exactly.
            if sb - 1e-6 > built.start() {
                close(built.elevation_at(sb - 1e-6).unwrap(), zb - g1 * 1e-6);
                let g = built.grade_at(sb - 1e-6).unwrap();
                assert!((g - g1).abs() < 1e-5, "grade before the BVC: {g} vs {g1}");
            }
            if se + 1e-6 < built.end() {
                close(built.elevation_at(se + 1e-6).unwrap(), ze + g2 * 1e-6);
                let g = built.grade_at(se + 1e-6).unwrap();
                assert!((g - g2).abs() < 1e-5, "grade after the EVC: {g} vs {g2}");
            }
        }
    }

    #[test]
    fn fixed_tangent_validates_and_gives_its_grade() {
        let t = fixed_tangent((0.0, 100.0), (100.0, 110.0)).unwrap();
        close(t.grade(), 0.1);
        close(t.elevation_at(50.0), 105.0);
        close(t.elevation_at(150.0), 115.0);
        assert!(fixed_tangent((0.0, 0.0), (0.0, 0.0)).is_err(), "same point");
        assert!(fixed_tangent((0.0, 0.0), (0.0, 5.0)).is_err(), "same station");
        assert!(fixed_tangent((10.0, 0.0), (5.0, 1.0)).is_err(), "falling station");
        assert!(fixed_tangent((f64::NAN, 0.0), (5.0, 1.0)).is_err());
        assert!(fixed_tangent((0.0, 0.0), (f64::INFINITY, 1.0)).is_err());
        // A hand-built tangent (the fields are public) is refused too.
        let bad = Entity::Tangent(Tangent { p1: (10.0, 0.0), p2: (5.0, 1.0) });
        assert!(pvis_from_chain(&[bad]).is_err());
    }

    #[test]
    fn free_curve_by_length_hand() {
        // Flat at 100, then 10 % up from (100, 100): PVI (100, 100). L=40
        // puts the BVC at 80 and the EVC at 120, on the second tangent
        // 2 m up.
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let c = free_curve(&t1, &t2, CurveBy::Length(40.0)).unwrap();
        at(c.pvi, 100.0, 100.0);
        close(c.g1, 0.0);
        close(c.g2, 0.1);
        at(c.bvc, 80.0, 100.0);
        at(c.evc, 120.0, 102.0);
        close(c.length, 40.0);
        assert_eq!(c.vcurve, VCurve::Parabola { length: Some(40.0), k: None });
        // The tangent after the curve starts at its EVC, but the chain only
        // needs its line.
        let pvis = pvis_from_chain(&[t1.into(), c.into(), t2.into()]).unwrap();
        assert_eq!(pvis.len(), 3);
        assert_eq!((pvis[0].station, pvis[0].elevation, pvis[0].curve), (0.0, 100.0, None));
        assert_eq!((pvis[1].station, pvis[1].elevation), (100.0, 100.0));
        assert_eq!(pvis[1].curve, Some(c.vcurve));
        assert_eq!((pvis[2].station, pvis[2].elevation), (200.0, 110.0));
        check_joins(&pvis);
    }

    #[test]
    fn free_curve_by_k_hand() {
        // K=10 on a 10 % grade change gives L = 10 · 10 = 100 m.
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let c = free_curve(&t1, &t2, CurveBy::K(10.0)).unwrap();
        at(c.pvi, 100.0, 100.0);
        close(c.length, 100.0);
        at(c.bvc, 50.0, 100.0);
        at(c.evc, 150.0, 105.0);
        assert_eq!(c.vcurve, VCurve::Parabola { length: None, k: Some(10.0) });
        let pvis = pvis_from_chain(&[t1.into(), c.into(), t2.into()]).unwrap();
        check_joins(&pvis);
    }

    #[test]
    fn free_curve_through_a_point_hand() {
        // The L=40 curve above passes through (110, 101.125): 10 m from the
        // PVI, the sag is 0.1·30²/(2·40) = 0.125 m above the 101 m tangent.
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let c = free_curve(&t1, &t2, CurveBy::Through((110.0, 101.125))).unwrap();
        close(c.length, 40.0);
        at(c.bvc, 80.0, 100.0);
        at(c.evc, 120.0, 102.0);
        assert_eq!(c.vcurve, VCurve::Parabola { length: Some(40.0), k: None });
        // No solution: a point above the tangents of a crest.
        let up = fixed_tangent((0.0, 0.0), (100.0, 10.0)).unwrap();
        let flat = fixed_tangent((100.0, 10.0), (200.0, 10.0)).unwrap();
        let e = free_curve(&up, &flat, CurveBy::Through((110.0, 20.0))).unwrap_err();
        assert!(e.0.contains("above the tangents"), "{e}");
        // Parallel tangents have no PVI.
        let par = fixed_tangent((50.0, 5.0), (150.0, 15.0)).unwrap();
        let e = free_curve(&up, &par, CurveBy::Length(20.0)).unwrap_err();
        assert!(e.0.contains("parallel"), "{e}");
        // A point at the PVI has no curve.
        let e = free_curve(&up, &flat, CurveBy::Through((100.0, 10.0))).unwrap_err();
        assert!(e.0.contains("PVI itself"), "{e}");
    }

    #[test]
    fn floating_curve_by_length_hand() {
        // 10 % up to (100, 10), then a 40 m curve ending at (120, 0), 12 m
        // below the tangent's extension there: Δg = 2·(−12)/40 = −0.6, so
        // the outgoing grade is −50 %.
        let t1 = fixed_tangent((0.0, 0.0), (100.0, 10.0)).unwrap();
        let c = floating_curve(&t1.into(), (120.0, 0.0), FloatBy::Length(40.0)).unwrap();
        at(c.pvi, 100.0, 10.0);
        close(c.g1, 0.1);
        close(c.g2, -0.5);
        at(c.bvc, 80.0, 8.0);
        at(c.evc, 120.0, 0.0);
        close(c.length, 40.0);
        assert_eq!(c.vcurve, VCurve::Parabola { length: Some(40.0), k: None });
        let pvis = pvis_from_chain(&[t1.into(), c.into()]).unwrap();
        assert_eq!(pvis.len(), 3);
        assert_eq!((pvis[0].station, pvis[0].elevation), (0.0, 0.0));
        assert_eq!((pvis[1].station, pvis[1].elevation), (100.0, 10.0));
        assert_eq!((pvis[2].station, pvis[2].elevation), (120.0, 0.0));
        check_joins(&pvis);
        // It can attach to a curve's outgoing line too: from the L=40 free
        // curve above (EVC (120, 102), 10 %), a 30 m floating curve through
        // (150, 102) has Δg = 2·(−3)/30 = −0.2 and starts back at its EVC.
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let free = free_curve(&fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap(), &t2, CurveBy::Length(40.0)).unwrap();
        let flo = floating_curve(&free.into(), (150.0, 102.0), FloatBy::Length(30.0)).unwrap();
        at(flo.bvc, 120.0, 102.0);
        at(flo.pvi, 135.0, 103.5);
        at(flo.evc, 150.0, 102.0);
        close(flo.g2, -0.1);
        // A point on the line has no curve.
        let e = floating_curve(&t1.into(), (120.0, 12.0), FloatBy::Length(40.0)).unwrap_err();
        assert!(e.0.contains("on the previous entity's line"), "{e}");
    }

    #[test]
    fn floating_curve_by_k_hand() {
        // Flat at 100, a point 0.5 m below the line 150 m on, K=100:
        // |Δg| = √(0.5/5000) = 1 %, so L = 100·100·0.01 = 100 m and the BVC
        // falls at 50, PVI at 100.
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let c = floating_curve(&t1.into(), (150.0, 99.5), FloatBy::K(100.0)).unwrap();
        at(c.bvc, 50.0, 100.0);
        at(c.pvi, 100.0, 100.0);
        at(c.evc, 150.0, 99.5);
        close(c.g1, 0.0);
        close(c.g2, -0.01);
        close(c.length, 100.0);
        assert_eq!(c.vcurve, VCurve::Parabola { length: None, k: Some(100.0) });
        let follow = fixed_tangent((150.0, 99.5), (250.0, 98.5)).unwrap();
        let pvis = pvis_from_chain(&[t1.into(), c.into(), follow.into()]).unwrap();
        assert_eq!(pvis.len(), 3);
        assert_eq!((pvis[1].station, pvis[1].elevation), (100.0, 100.0));
        assert_eq!((pvis[2].station, pvis[2].elevation), (250.0, 98.5));
        check_joins(&pvis);
    }

    #[test]
    fn chain_takes_a_floating_curve_after_a_curve() {
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let free = free_curve(&t1, &t2, CurveBy::Length(40.0)).unwrap(); // EVC (120, 102), 10 %
        // Touching: the floating curve starts at the free curve's EVC.
        let touch = floating_curve(&free.into(), (150.0, 102.0), FloatBy::Length(30.0)).unwrap();
        at(touch.bvc, 120.0, 102.0);
        at(touch.evc, 150.0, 102.0);
        let pvis = pvis_from_chain(&[t1.into(), free.into(), touch.into()]).unwrap();
        assert_eq!(pvis.len(), 4);
        assert_eq!((pvis[2].station, pvis[2].elevation), (135.0, 103.5));
        assert_eq!(pvis[2].curve, Some(touch.vcurve));
        assert_eq!((pvis[3].station, pvis[3].elevation), (150.0, 102.0));
        check_joins(&pvis);
        // With a gap: its BVC is 20 m along the free curve's outgoing line.
        let gap = floating_curve(&free.into(), (160.0, 103.0), FloatBy::Length(20.0)).unwrap();
        at(gap.bvc, 140.0, 104.0);
        at(gap.pvi, 150.0, 105.0);
        at(gap.evc, 160.0, 103.0);
        let pvis = pvis_from_chain(&[t1.into(), free.into(), gap.into()]).unwrap();
        assert_eq!(pvis.len(), 4);
        assert_eq!((pvis[2].station, pvis[2].elevation), (150.0, 105.0));
        assert_eq!(pvis[3].station, 160.0);
        check_joins(&pvis);
    }

    #[test]
    fn chain_refuses_curve_curve_join_mismatches() {
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let free = free_curve(&t1, &t2, CurveBy::Length(40.0)).unwrap(); // EVC (120, 102), 10 %
        // Another grade: a curve attached to a 5 % line.
        let five = fixed_tangent((0.0, 0.0), (100.0, 5.0)).unwrap();
        let other = floating_curve(&five.into(), (150.0, 0.0), FloatBy::Length(20.0)).unwrap();
        let e = pvis_from_chain(&[t1.into(), free.into(), other.into()]).unwrap_err();
        assert!(e.0.contains("grades differ"), "{e}");
        // The same grade, 1 m off: a curve attached to a line 1 m above.
        let lifted = fixed_tangent((120.0, 103.0), (200.0, 111.0)).unwrap();
        let off = floating_curve(&lifted.into(), (150.0, 103.0), FloatBy::Length(30.0)).unwrap();
        let e = pvis_from_chain(&[t1.into(), free.into(), off.into()]).unwrap_err();
        assert!(e.0.contains("off the first's outgoing tangent"), "{e}");
        // A curve that starts before the first one ends.
        let back = floating_curve(&free.into(), (150.0, 101.0), FloatBy::Length(40.0)).unwrap();
        assert!(back.bvc.0 < free.evc.0);
        let e = pvis_from_chain(&[t1.into(), free.into(), back.into()]).unwrap_err();
        assert!(e.0.contains("before the first ends"), "{e}");
    }

    #[test]
    fn chain_join_checks() {
        let t1 = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let t2 = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let c = free_curve(&t1, &t2, CurveBy::Length(40.0)).unwrap();
        // A tangent with another grade.
        let steep = fixed_tangent((0.0, 100.0), (100.0, 101.0)).unwrap();
        let e = pvis_from_chain(&[steep.into(), c.into()]).unwrap_err();
        assert!(e.0.contains("grades differ"), "{e}");
        // A tangent 1 m above: the BVC is off it.
        let lifted = fixed_tangent((0.0, 101.0), (100.0, 101.0)).unwrap();
        let e = pvis_from_chain(&[lifted.into(), c.into()]).unwrap_err();
        assert!(e.0.contains("off the tangent"), "{e}");
        // The same at the curve's end, against the following tangent.
        let low = fixed_tangent((100.0, 99.0), (200.0, 109.0)).unwrap();
        let e = pvis_from_chain(&[t1.into(), c.into(), low.into()]).unwrap_err();
        assert!(e.0.contains("off the tangent"), "{e}");
        // A curve cannot start the chain.
        let e = pvis_from_chain(&[c.into(), t2.into()]).unwrap_err();
        assert!(e.0.contains("must start with a tangent"), "{e}");
    }

    #[test]
    fn chain_refuses_backwards_pvis_and_overlaps() {
        // A 400 m floating curve ending at (200, −20) from a tangent
        // 100..200 at 0: its PVI is at station −100, before the chain's
        // first PVI.
        let t1 = fixed_tangent((100.0, 0.0), (200.0, 0.0)).unwrap();
        let c = floating_curve(&t1.into(), (200.0, -20.0), FloatBy::Length(400.0)).unwrap();
        let e = pvis_from_chain(&[t1.into(), c.into()]).unwrap_err();
        assert!(e.0.contains("runs backwards"), "{e}");
        // A curve longer than the room to the first PVI overlaps it.
        let flat = fixed_tangent((0.0, 100.0), (100.0, 100.0)).unwrap();
        let up = fixed_tangent((100.0, 100.0), (200.0, 110.0)).unwrap();
        let long = free_curve(&flat, &up, CurveBy::Length(300.0)).unwrap();
        let e = pvis_from_chain(&[flat.into(), long.into(), up.into()]).unwrap_err();
        assert!(e.0.contains("overlaps"), "{e}");
        // Parallel tangents in the chain have no PVI.
        let par = fixed_tangent((100.0, 105.0), (200.0, 105.0)).unwrap();
        let e = pvis_from_chain(&[flat.into(), par.into()]).unwrap_err();
        assert!(e.0.contains("parallel"), "{e}");
    }
}
