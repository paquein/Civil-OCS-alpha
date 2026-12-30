// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing a design profile in the profile editor window (ORCHESTRATOR.md,
//! 'Alignment and profile editor window'), the profile counterpart of
//! [`crate::edit_session`].
//!
//! [`ProfileEditSession`] holds a PVI list and the profile built from it,
//! with undo and redo. Its tools are [`crate::profile_edit`]'s: insert,
//! delete, move a PVI and set its curve; a refused edit changes nothing (not
//! even the undo and redo stacks) and returns the user-facing message.
//! [`ProfileEditSession::changed_pvis`] lists the PVIs the edits add, remove
//! or change against the profile as opened, for the Save review list.
//!
//! The window's grips are [`Grip::Pvi`] and [`Grip::CurveLength`]. A PVI grip
//! moves the PVI (its curve follows); a curve-length grip sits at the curve's
//! end (EVC) and changes the length with the PVI fixed, in the curve kind it
//! was stored in: a parabola by length or K, a circular curve by length or
//! radius, or an unsymmetric curve's out length. A drag is previewed live
//! without touching the undo stack, then committed as one undo step, or
//! cancelled. Every tool cancels an open preview before it reads the PVIs.
//!
//! The data is taken as given: this module edits the PVIs and leaves the
//! rest of the profile data (name, alignment, description, source, links)
//! alone. It is meant for design profiles; it doesn't check the source.

use std::fmt;

use crate::profile::{Element, Profile, ProfileData, Pvi, VCurve};
use crate::profile_edit::{self, SAME_STATION};

/// A grip on the profile in the editor window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    /// The PVI itself: a drag moves its station and elevation, and its curve
    /// follows.
    Pvi { index: usize },
    /// The end of the vertical curve at PVI `index`: a drag changes the
    /// curve's length, the PVI staying put.
    CurveLength { index: usize },
}

/// A grip and where it sits on the current profile, for drawing it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GripInfo {
    pub grip: Grip,
    pub station: f64,
    pub elevation: f64,
}

/// The values a grip drag is changing, for the live readout in the editor.
/// Each is filled for the grips that change it and `None` otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GripValues {
    /// The PVI's new station, for a `Pvi` grip.
    pub station: Option<f64>,
    /// The PVI's new elevation, for a `Pvi` grip.
    pub elevation: Option<f64>,
    /// The curve's new length (both sides together), for a `CurveLength`
    /// grip.
    pub curve_length: Option<f64>,
}

/// A PVI that a session's edits changed, removed or added, for the Save
/// review list. The list is against the profile as opened.
#[derive(Debug, Clone, PartialEq)]
pub enum PviChange {
    /// A saved PVI whose station, elevation or curve the edit changed.
    Changed(PviDifference),
    /// A saved PVI the edit removed.
    Removed { saved: usize, pvi: Pvi },
    /// A PVI the edit added.
    Added { current: usize, pvi: Pvi },
}

impl PviChange {
    /// The saved profile's PVI this change is about, when it has one
    /// (`None` for a PVI the edit added).
    pub fn saved_index(&self) -> Option<usize> {
        match self {
            Self::Changed(d) => Some(d.saved),
            Self::Removed { saved, .. } => Some(*saved),
            Self::Added { .. } => None,
        }
    }

    /// The station the change is listed at: where the PVI was saved, or
    /// where it was added.
    fn station(&self) -> f64 {
        match self {
            Self::Changed(d) => d.before.station,
            Self::Removed { pvi, .. } => pvi.station,
            Self::Added { pvi, .. } => pvi.station,
        }
    }
}

/// A saved PVI and its counterpart after the edit.
#[derive(Debug, Clone, PartialEq)]
pub struct PviDifference {
    /// Index in the saved profile.
    pub saved: usize,
    /// Index in the edited profile.
    pub current: usize,
    pub before: Pvi,
    pub after: Pvi,
}

impl fmt::Display for PviChange {
    /// One review-list line, in plain stations.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed(d) => {
                let mut parts = Vec::new();
                if (d.after.station - d.before.station).abs() > SAME_STATION {
                    parts.push(format!("station {:.3} -> {:.3}", d.before.station, d.after.station));
                }
                if (d.after.elevation - d.before.elevation).abs() > 1e-9 {
                    parts.push(format!("elevation {:.3} -> {:.3}", d.before.elevation, d.after.elevation));
                }
                if d.before.curve != d.after.curve {
                    parts.push("curve changed".into());
                }
                write!(f, "PVI {} (station {:.3}): {}", d.saved, d.before.station, parts.join(", "))
            }
            Self::Removed { saved, pvi } => write!(f, "PVI {saved} (station {:.3}): removed", pvi.station),
            Self::Added { current, pvi } => write!(f, "new PVI {current} (station {:.3})", pvi.station),
        }
    }
}

/// A design profile being edited as a PVI list.
pub struct ProfileEditSession {
    /// The profile as opened; the changed list is measured against it.
    saved: Profile,
    /// The stored data the edit starts from: name, alignment, description,
    /// source and links. Its PVIs are replaced by the edited ones.
    saved_data: ProfileData,
    /// The PVIs being edited, in order.
    pvis: Vec<Pvi>,
    /// The profile built from [`Self::pvis`].
    current: Profile,
    undo: Vec<State>,
    redo: Vec<State>,
    /// The grip drag being previewed, if any. Its changes are not in the
    /// undo stack until [`Self::commit_drag`].
    drag: Option<Drag>,
}

#[derive(Clone)]
struct State {
    pvis: Vec<Pvi>,
    current: Profile,
}

/// A drag in progress: the grip and the state it started from. Every preview
/// is computed from [`Self::before`], so a drag is a function of the pointer,
/// not of the previews along the way.
#[derive(Clone)]
struct Drag {
    grip: Grip,
    before: State,
}

impl ProfileEditSession {
    /// Open `data` for editing its PVIs. Refused with the user-facing message
    /// when the profile can't be built (fewer than 2 PVIs, curves that don't
    /// fit); the editor opens such a profile view-only.
    pub fn open(data: &ProfileData) -> Result<Self, String> {
        let current = Profile::new(&data.pvis).map_err(|e| e.to_string())?;
        Ok(Self { saved: current.clone(), saved_data: data.clone(), pvis: data.pvis.clone(), current, undo: Vec::new(), redo: Vec::new(), drag: None })
    }

    /// The profile as opened. An edit's changed list is measured against
    /// this.
    pub fn saved(&self) -> &Profile {
        &self.saved
    }

    /// The saved profile's PVIs, which the changed list indexes.
    pub fn saved_pvis(&self) -> &[Pvi] {
        &self.saved_data.pvis
    }

    /// The PVIs being edited, in order.
    pub fn pvis(&self) -> &[Pvi] {
        &self.pvis
    }

    /// The profile as edited, built from [`Self::pvis`].
    pub fn profile(&self) -> &Profile {
        &self.current
    }

    /// The profile as edited, in stored form (what Save writes): the opened
    /// data with the edited PVIs.
    pub fn data(&self) -> ProfileData {
        ProfileData { pvis: self.pvis.clone(), ..self.saved_data.clone() }
    }

    /// Insert a PVI (no curve) at `station`, `elevation`: between its
    /// neighbours, or as the new first or last PVI past either end (the
    /// profile extends). A station within 1 mm of a PVI, an end included, is
    /// refused as that PVI. Returns the new PVI's index; an open grip
    /// preview is cancelled first. Whether the station is on the alignment
    /// is the caller's check: the session does not know the alignment.
    pub fn insert(&mut self, station: f64, elevation: f64) -> Result<usize, String> {
        self.cancel_drag();
        if !station.is_finite() || !elevation.is_finite() {
            return Err("The point is not a position".into());
        }
        let pvis = profile_edit::insert(&self.pvis, station, elevation).map_err(|e| e.to_string())?;
        let index = pvis.iter().position(|q| q.station == station).ok_or("The inserted PVI is not in the list")?;
        self.apply(pvis)?;
        Ok(index)
    }

    /// Delete PVI `index`; the profile keeps at least 2, and a new end PVI
    /// loses its curve. An open grip preview is cancelled first.
    pub fn delete(&mut self, index: usize) -> Result<(), String> {
        self.cancel_drag();
        let pvis = profile_edit::delete(&self.pvis, index).map_err(|e| e.to_string())?;
        self.apply(pvis)
    }

    /// Move PVI `index` to `station`, `elevation`, without passing its
    /// neighbours; it keeps its curve. An open grip preview is cancelled
    /// first.
    pub fn move_pvi(&mut self, index: usize, station: f64, elevation: f64) -> Result<(), String> {
        self.cancel_drag();
        if !station.is_finite() || !elevation.is_finite() {
            return Err("The point is not a position".into());
        }
        let pvis = profile_edit::move_to(&self.pvis, index, station, elevation).map_err(|e| e.to_string())?;
        self.apply(pvis)
    }

    /// Set (or with `None` clear) the curve at PVI `index`; not at the ends.
    /// An open grip preview is cancelled first.
    pub fn set_curve(&mut self, index: usize, curve: Option<VCurve>) -> Result<(), String> {
        self.cancel_drag();
        let pvis = profile_edit::set_curve(&self.pvis, index, curve).map_err(|e| e.to_string())?;
        self.apply(pvis)
    }

    /// Undo the last accepted edit; true when there was one. An open grip
    /// preview counts as the last edit: it is cancelled and true is
    /// returned, leaving the undo stack untouched.
    pub fn undo(&mut self) -> bool {
        if self.cancel_drag() {
            return true;
        }
        let Some(previous) = self.undo.pop() else { return false };
        let current = State { pvis: std::mem::replace(&mut self.pvis, previous.pvis), current: std::mem::replace(&mut self.current, previous.current) };
        self.redo.push(current);
        true
    }

    /// Redo the last undone edit; true when there was one. An open grip
    /// preview can't be redone, so it is cancelled and false is returned.
    pub fn redo(&mut self) -> bool {
        if self.cancel_drag() {
            return false;
        }
        let Some(next) = self.redo.pop() else { return false };
        let current = State { pvis: std::mem::replace(&mut self.pvis, next.pvis), current: std::mem::replace(&mut self.current, next.current) };
        self.undo.push(current);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The grips on the current profile, in drawing order: each PVI, then
    /// the end of its vertical curve when it has one.
    pub fn grips(&self) -> Vec<GripInfo> {
        let mut out = Vec::with_capacity(self.pvis.len() * 2);
        for (index, pvi) in self.pvis.iter().enumerate() {
            out.push(GripInfo { grip: Grip::Pvi { index }, station: pvi.station, elevation: pvi.elevation });
            if let Some((station, elevation)) = curve_end(*pvi, &self.current) {
                out.push(GripInfo { grip: Grip::CurveLength { index }, station, elevation });
            }
        }
        out
    }

    /// Where `grip` sits on the current profile. Refused when the grip isn't
    /// there (no such PVI, a PVI without a curve for a curve-length grip).
    pub fn grip_point(&self, grip: Grip) -> Result<(f64, f64), String> {
        grip_point_in(&self.pvis, &self.current, grip)
    }

    /// The grip being dragged, if a preview is open.
    pub fn dragging(&self) -> Option<Grip> {
        self.drag.as_ref().map(|d| d.grip)
    }

    /// Drag `grip` to `to` (station, elevation), previewing the edit: the
    /// session's profile follows, but the undo stack is not touched until
    /// [`Self::commit_drag`]. Returns the live values for the readout. A drag
    /// that can't be applied changes nothing and is refused with the message;
    /// the preview stays where it was.
    ///
    /// A curve-length grip reads the pointer's station only: the elevation
    /// follows the curve. Dragging another grip commits the open preview
    /// first. Every preview is computed from the state the drag started in,
    /// so a drag follows the pointer rather than accumulating its own steps.
    pub fn drag(&mut self, grip: Grip, to: (f64, f64)) -> Result<GripValues, String> {
        let (station, elevation) = to;
        if !station.is_finite() || !elevation.is_finite() {
            return Err("The drag point is not a position".into());
        }
        if self.drag.as_ref().is_some_and(|d| d.grip != grip) {
            self.commit_drag();
        }
        let continuing = self.drag.is_some();
        let before = match &self.drag {
            Some(d) => d.before.clone(),
            None => State { pvis: self.pvis.clone(), current: self.current.clone() },
        };
        let (values, pvis) = grip_drag(&before.pvis, &before.current, grip, to)?;
        let current = Profile::new(&pvis).map_err(|e| e.to_string())?;
        self.pvis = pvis;
        self.current = current;
        if !continuing {
            self.drag = Some(Drag { grip, before });
        }
        Ok(values)
    }

    /// Commit the open grip drag as one undo step; true when it changed
    /// something. Does nothing (and returns false) with no drag open or a
    /// drag that ended where it started.
    pub fn commit_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        if drag.before.pvis == self.pvis {
            return false;
        }
        self.undo.push(drag.before);
        self.redo.clear();
        true
    }

    /// Abandon the open grip drag, restoring the state it started from;
    /// true when there was one. The undo stack is not touched.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.pvis = drag.before.pvis;
        self.current = drag.before.current;
        true
    }

    /// The saved profile's PVIs the edit changes or removes, and the PVIs it
    /// adds, in station order. Empty when the edit changes nothing. A
    /// preview in progress counts as the edit. This is the Save review list.
    pub fn changed_pvis(&self) -> Vec<PviChange> {
        let mut out = diff_pvis(&self.saved_data.pvis, &self.pvis);
        out.sort_by(|a, b| a.station().total_cmp(&b.station()));
        out
    }

    /// Build from `pvis`, then keep the accepted state and push the old one
    /// for undo. A refused rebuild changes nothing (not even the undo/redo
    /// stacks) and returns the message.
    fn apply(&mut self, pvis: Vec<Pvi>) -> Result<(), String> {
        let current = Profile::new(&pvis).map_err(|e| e.to_string())?;
        let previous = State { pvis: std::mem::replace(&mut self.pvis, pvis), current: std::mem::replace(&mut self.current, current) };
        self.undo.push(previous);
        self.redo.clear();
        Ok(())
    }
}

/// PVI `index`, checking the table has it.
fn pvi_at(pvis: &[Pvi], index: usize) -> Result<&Pvi, String> {
    pvis.get(index).ok_or_else(|| format!("PVI {} is not in the table (it has {})", index + 1, pvis.len()))
}

/// The built vertical curve at `pvi`, when it has one. `pvi` is matched by
/// its station and elevation in the profile as built, so the geometry is
/// [`Profile`]'s, not recomputed here.
fn curve_element(profile: &Profile, pvi: Pvi) -> Option<Element> {
    profile.elements.iter().copied().find(|e| match *e {
        Element::Parabola { pvi: (s, z), .. } => (s - pvi.station).abs() < 1e-9 && (z - pvi.elevation).abs() < 1e-9,
        _ => false,
    })
}

/// Where the vertical curve at `pvi` ends (its EVC): station and elevation on
/// the curve.
fn curve_end(pvi: Pvi, profile: &Profile) -> Option<(f64, f64)> {
    let element = curve_element(profile, pvi)?;
    let Element::Parabola { pvi: (s, _), lout, .. } = element else { return None };
    let end = s + lout;
    Some((end, element.at(end).0))
}

/// Where `grip` sits on the profile `current`, built from `pvis`.
fn grip_point_in(pvis: &[Pvi], current: &Profile, grip: Grip) -> Result<(f64, f64), String> {
    match grip {
        Grip::Pvi { index } => pvi_at(pvis, index).map(|p| (p.station, p.elevation)),
        Grip::CurveLength { index } => {
            let pvi = *pvi_at(pvis, index)?;
            curve_end(pvi, current).ok_or_else(|| format!("PVI {} has no curve", index + 1))
        }
    }
}

/// The PVI list after dragging `grip` to `to`, and the live values for the
/// readout.
fn grip_drag(pvis: &[Pvi], current: &Profile, grip: Grip, to: (f64, f64)) -> Result<(GripValues, Vec<Pvi>), String> {
    let (station, elevation) = to;
    match grip {
        Grip::Pvi { index } => {
            let pvis = profile_edit::move_to(pvis, index, station, elevation).map_err(|e| e.to_string())?;
            Ok((GripValues { station: Some(station), elevation: Some(elevation), ..GripValues::default() }, pvis))
        }
        Grip::CurveLength { index } => {
            let pvi = *pvi_at(pvis, index)?;
            let Some(Element::Parabola { pvi: (ps, _), g1, g2, .. }) = curve_element(current, pvi) else {
                return Err(format!("PVI {} has no curve", index + 1));
            };
            // The EVC's distance from the PVI is the out length; the other
            // side keeps it for an unsymmetric curve and mirrors it
            // otherwise.
            let reach = station - ps;
            if reach <= SAME_STATION {
                return Err(format!("The curve at PVI {} cannot pass its PVI", index + 1));
            }
            let (curve, length) = curve_with_length(pvi.curve, reach, g1, g2)?;
            let pvis = profile_edit::set_curve(pvis, index, Some(curve)).map_err(|e| e.to_string())?;
            Ok((GripValues { curve_length: Some(length), ..GripValues::default() }, pvis))
        }
    }
}

/// The curve at a PVI as stored, changed to have its end `reach` metres past
/// the PVI (the length for a symmetric curve, the out length for an
/// unsymmetric one), and that curve's new total length. The curve keeps the
/// kind and parameter it was stored with (length, K, radius or the two
/// unsymmetric lengths).
fn curve_with_length(curve: Option<VCurve>, reach: f64, g1: f64, g2: f64) -> Result<(VCurve, f64), String> {
    match curve {
        Some(VCurve::Parabola { length: Some(_), k }) => Ok((VCurve::Parabola { length: Some(2.0 * reach), k }, 2.0 * reach)),
        Some(VCurve::Parabola { k: Some(_), .. }) => {
            // `Profile::build` turns K into a length of K × 100 × |Δg|.
            let dg = (g2 - g1).abs() * 100.0;
            if dg < 1e-12 {
                return Err("The grades either side of the PVI are the same: the curve has no length".into());
            }
            let length = 2.0 * reach;
            Ok((VCurve::Parabola { length: None, k: Some(length / dg) }, length))
        }
        Some(VCurve::Circular { length: Some(_), radius }) => Ok((VCurve::Circular { length: Some(2.0 * reach), radius }, 2.0 * reach)),
        Some(VCurve::Circular { radius: Some(_), .. }) => {
            // `Profile::build` turns a radius into length R × |Δatan(g)|.
            let turn = (g2.atan() - g1.atan()).abs();
            if turn < 1e-12 {
                return Err("The grades either side of the PVI are the same: the curve has no length".into());
            }
            let length = 2.0 * reach;
            Ok((VCurve::Circular { length: None, radius: Some(length / turn) }, length))
        }
        Some(VCurve::Unsymmetric { length_in, .. }) => Ok((VCurve::Unsymmetric { length_in, length_out: reach }, length_in + reach)),
        _ => Err("The PVI has no curve".into()),
    }
}

/// What the edit did to the PVIs: the saved and edited lists compared
/// against each other. Identical PVIs are matched in order (a longest common
/// subsequence); in each gap between them, a saved and an edited PVI at the
/// same station are the same PVI changed (a curve or elevation edit, as when
/// a delete shifts the list), the rest are paired in order as moved PVIs,
/// and whatever is left was removed or added.
fn diff_pvis(saved: &[Pvi], current: &[Pvi]) -> Vec<PviChange> {
    let (n, m) = (saved.len(), current.len());
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if saved[i] == current[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let mut anchors = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if saved[i] == current[j] {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    anchors.push((n, m));

    let mut out = Vec::new();
    let (mut si, mut ci) = (0, 0);
    for (mi, mj) in anchors {
        diff_gap(&saved[si..mi], si, &current[ci..mj], ci, &mut out);
        si = mi + 1;
        ci = mj + 1;
    }
    out
}

/// The changes in one gap between unchanged PVIs; `si` and `ci` are the
/// saved and edited index of the gap's first PVI.
fn diff_gap(saved: &[Pvi], si: usize, current: &[Pvi], ci: usize, out: &mut Vec<PviChange>) {
    let mut used_saved = vec![false; saved.len()];
    let mut used_current = vec![false; current.len()];
    // Same station: the same PVI with its elevation or curve changed.
    let (mut a, mut b) = (0, 0);
    while a < saved.len() && b < current.len() {
        let (ds, dc) = (saved[a].station, current[b].station);
        if (ds - dc).abs() < SAME_STATION {
            if saved[a] != current[b] {
                out.push(PviChange::Changed(PviDifference { saved: si + a, current: ci + b, before: saved[a], after: current[b] }));
            }
            used_saved[a] = true;
            used_current[b] = true;
            a += 1;
            b += 1;
        } else if ds < dc {
            a += 1;
        } else {
            b += 1;
        }
    }
    // The rest: pair in order as moved PVIs, then what remains was removed
    // or added.
    let rest_saved: Vec<usize> = (0..saved.len()).filter(|&k| !used_saved[k]).collect();
    let rest_current: Vec<usize> = (0..current.len()).filter(|&k| !used_current[k]).collect();
    let paired = rest_saved.len().min(rest_current.len());
    for k in 0..paired {
        let (a, b) = (rest_saved[k], rest_current[k]);
        if saved[a] != current[b] {
            out.push(PviChange::Changed(PviDifference { saved: si + a, current: ci + b, before: saved[a], after: current[b] }));
        }
    }
    for &a in &rest_saved[paired..] {
        out.push(PviChange::Removed { saved: si + a, pvi: saved[a] });
    }
    for &b in &rest_current[paired..] {
        out.push(PviChange::Added { current: ci + b, pvi: current[b] });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five PVIs: 0:100, 100:102 (L 40: 80–120), 200:101, 300:103
    /// (L 40: 280–320), 400:100.
    fn data() -> ProfileData {
        ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            desc: Some("Finished grade".into()),
            pvis: vec![
                Pvi::new(0.0, 100.0),
                Pvi { curve: Some(VCurve::Parabola { length: Some(40.0), k: None }), ..Pvi::new(100.0, 102.0) },
                Pvi::new(200.0, 101.0),
                Pvi { curve: Some(VCurve::Parabola { length: Some(40.0), k: None }), ..Pvi::new(300.0, 103.0) },
                Pvi::new(400.0, 100.0),
            ],
            ..Default::default()
        }
    }

    fn stations(s: &ProfileEditSession) -> Vec<f64> {
        s.pvis().iter().map(|p| p.station).collect()
    }

    #[test]
    fn opens_and_keeps_the_stored_data() {
        let data = data();
        let mut s = ProfileEditSession::open(&data).expect("the five-PVI profile opens");
        assert_eq!(s.pvis(), data.pvis.as_slice());
        assert_eq!(s.saved_pvis(), data.pvis.as_slice());
        assert_eq!(s.data(), data, "opening changes nothing");
        assert!((s.saved().start() - 0.0).abs() < 1e-9);
        assert!((s.saved().end() - 400.0).abs() < 1e-9);
        assert!((s.profile().end() - 400.0).abs() < 1e-9);
        assert!(s.changed_pvis().is_empty());
        assert!(!s.can_undo() && !s.can_redo());

        // An edit keeps the rest of the data and replaces only the PVIs.
        s.insert(150.0, 101.5).unwrap();
        let edited = s.data();
        assert_eq!((edited.name.as_str(), edited.alignment.as_str(), edited.desc.as_deref()), ("FG", "Main", Some("Finished grade")));
        assert_eq!(edited.pvis.len(), 6);
        assert!(edited.gaps.is_empty());
        assert_eq!(edited.pvis[2], Pvi::new(150.0, 101.5));

        // A profile that can't be built refuses, for the window to open it
        // view-only.
        let bad = ProfileData { pvis: vec![Pvi::new(0.0, 100.0)], ..Default::default() };
        let Err(e) = ProfileEditSession::open(&bad) else { panic!("a one-PVI profile must refuse") };
        assert!(e.contains("at least 2"), "{e}");
    }

    #[test]
    fn insert_delete_move_and_set_curve() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        // Insert between 100 and 200: index 2, an undo step.
        assert_eq!(s.insert(150.0, 101.5).unwrap(), 2);
        assert_eq!(stations(&s), [0.0, 100.0, 150.0, 200.0, 300.0, 400.0]);
        assert_eq!((s.pvis()[2].elevation, s.pvis()[2].curve), (101.5, None));
        assert!(s.can_undo() && !s.can_redo());
        assert_eq!(s.changed_pvis(), vec![PviChange::Added { current: 2, pvi: Pvi::new(150.0, 101.5) }]);

        // Delete it again: the saved list is back.
        s.delete(2).unwrap();
        assert_eq!(s.pvis(), data().pvis.as_slice());
        assert!(s.changed_pvis().is_empty());

        // Move PVI 2 (station 200) 10 m on and 0.5 m up.
        s.move_pvi(2, 210.0, 101.5).unwrap();
        assert_eq!((s.pvis()[2].station, s.pvis()[2].elevation), (210.0, 101.5));

        // Set a 60 m curve at PVI 1.
        s.set_curve(1, Some(VCurve::Parabola { length: Some(60.0), k: None })).unwrap();
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Parabola { length: Some(60.0), k: None }));

        // The changed list, in station order: PVI 1's curve, then the move.
        let changes = s.changed_pvis();
        assert_eq!(changes.len(), 2, "{changes:?}");
        let PviChange::Changed(curve) = &changes[0] else { panic!("{changes:?}") };
        assert_eq!((curve.saved, curve.current), (1, 1));
        assert_eq!((curve.before.curve, curve.after.curve), (Some(VCurve::Parabola { length: Some(40.0), k: None }), Some(VCurve::Parabola { length: Some(60.0), k: None })));
        let PviChange::Changed(moved) = &changes[1] else { panic!("{changes:?}") };
        assert_eq!((moved.saved, moved.current), (2, 2));
        assert_eq!((moved.before.station, moved.after.station), (200.0, 210.0));
        assert_eq!((moved.before.elevation, moved.after.elevation), (101.0, 101.5));
    }

    /// Past either end the profile extends by a new end PVI, as one undo
    /// step and one entry in the review list.
    #[test]
    fn extending_inserts_are_one_undo_step() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        assert_eq!(s.insert(450.0, 99.0).unwrap(), 5);
        assert_eq!(stations(&s), [0.0, 100.0, 200.0, 300.0, 400.0, 450.0]);
        assert_eq!(s.pvis()[5].curve, None, "a new end has no curve");
        assert!(s.changed_pvis().iter().any(|c| matches!(c, PviChange::Added { current: 5, .. })), "{:?}", s.changed_pvis());
        assert!(s.undo());
        assert_eq!(s.pvis(), data().pvis.as_slice());

        assert_eq!(s.insert(-10.0, 101.0).unwrap(), 0);
        assert_eq!(stations(&s), [-10.0, 0.0, 100.0, 200.0, 300.0, 400.0]);
        assert!(s.undo());
        assert_eq!(s.pvis(), data().pvis.as_slice());
    }

    #[test]
    fn refused_tools_change_nothing() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        let before = s.pvis().to_vec();
        // 400 is the last PVI: the same station, not an extension.
        let e = s.insert(400.0, 100.0).unwrap_err();
        assert!(e.contains("already a PVI"), "{e}");
        let e = s.insert(100.0005, 101.0).unwrap_err();
        assert!(e.contains("already a PVI"), "{e}");
        let e = s.insert(110.0, 102.0).unwrap_err();
        assert!(e.contains("no room"), "{e}");
        let e = s.move_pvi(1, 200.0, 102.0).unwrap_err();
        assert!(e.contains("would pass the next PVI"), "{e}");
        let e = s.move_pvi(9, 0.0, 0.0).unwrap_err();
        assert!(e.contains("No such PVI"), "{e}");
        let e = s.delete(9).unwrap_err();
        assert!(e.contains("No such PVI"), "{e}");
        let e = s.set_curve(0, Some(VCurve::Parabola { length: Some(10.0), k: None })).unwrap_err();
        assert!(e.contains("first and last PVIs"), "{e}");
        let e = s.set_curve(1, Some(VCurve::Parabola { length: None, k: Some(100.0) })).unwrap_err();
        assert!(e.contains("overlaps"), "{e}");
        let e = s.insert(f64::NAN, 100.0).unwrap_err();
        assert!(e.contains("not a position"), "{e}");
        assert_eq!(s.pvis(), before.as_slice(), "a refused tool changes nothing");
        assert!(!s.can_undo() && !s.can_redo(), "a refusal is not an undo step");
        assert!(s.changed_pvis().is_empty());

        // A refusal doesn't clear the redo stack either.
        s.insert(150.0, 101.5).unwrap();
        assert!(s.undo());
        assert!(s.can_redo());
        // 400 is the last PVI: the same station, so the insert is refused.
        assert!(s.insert(400.0, 100.0).is_err());
        assert!(s.can_redo(), "the refusal leaves redo alone");

        // Two PVIs are the minimum.
        let mut two = ProfileEditSession::open(&ProfileData { pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)], ..Default::default() }).unwrap();
        let e = two.delete(0).unwrap_err();
        assert!(e.contains("at least 2"), "{e}");
        assert_eq!(stations(&two), [0.0, 100.0]);
    }

    #[test]
    fn undo_and_redo_walk_the_edits() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        let saved = s.pvis().to_vec();
        s.insert(150.0, 101.5).unwrap();
        s.move_pvi(0, 10.0, 100.0).unwrap();
        s.set_curve(2, None).unwrap();
        let edited = s.pvis().to_vec();
        assert!(s.undo() && s.undo() && s.undo());
        assert_eq!(s.pvis(), saved.as_slice());
        assert!(s.can_redo());
        assert!(!s.undo(), "nothing left to undo");
        assert!(s.redo() && s.redo() && s.redo());
        assert_eq!(s.pvis(), edited.as_slice());
        assert!(!s.redo(), "nothing left to redo");
        // A new edit clears the redo stack.
        s.undo();
        assert!(s.can_redo());
        s.insert(250.0, 102.0).unwrap();
        assert!(!s.can_redo());
    }

    #[test]
    fn grips_sit_on_the_pvis_and_curve_ends() {
        let s = ProfileEditSession::open(&data()).unwrap();
        let grips = s.grips();
        let kinds: Vec<Grip> = grips.iter().map(|g| g.grip).collect();
        assert_eq!(
            kinds,
            [
                Grip::Pvi { index: 0 },
                Grip::Pvi { index: 1 },
                Grip::CurveLength { index: 1 },
                Grip::Pvi { index: 2 },
                Grip::Pvi { index: 3 },
                Grip::CurveLength { index: 3 },
                Grip::Pvi { index: 4 },
            ]
        );
        let at = |i: usize| (grips[i].station, grips[i].elevation);
        assert_eq!(at(1), (100.0, 102.0));
        // The 40 m curves run 80..120 and 280..320; their ends are on the
        // curve: 101.8 and 102.4.
        assert_eq!(at(2).0, 120.0);
        assert!((at(2).1 - 101.8).abs() < 1e-9, "{:?}", at(2));
        assert_eq!(at(5).0, 320.0);
        assert!((at(5).1 - 102.4).abs() < 1e-9, "{:?}", at(5));
        for g in &grips {
            assert_eq!(s.grip_point(g.grip).unwrap(), (g.station, g.elevation));
        }
        // A PVI without a curve has no curve grip.
        let e = s.grip_point(Grip::CurveLength { index: 2 }).unwrap_err();
        assert!(e.contains("no curve"), "{e}");
        let e = s.grip_point(Grip::Pvi { index: 9 }).unwrap_err();
        assert!(e.contains("not in the table"), "{e}");
    }

    #[test]
    fn a_curve_length_drag_previews_commits_and_cancels() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        // Drag PVI 1's curve end from 120 to 130: a 60 m curve.
        let v = s.drag(Grip::CurveLength { index: 1 }, (130.0, 0.0)).unwrap();
        assert_eq!(v, GripValues { station: None, elevation: None, curve_length: Some(60.0) });
        assert_eq!(s.dragging(), Some(Grip::CurveLength { index: 1 }));
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Parabola { length: Some(60.0), k: None }));
        assert!(!s.can_undo(), "a preview is not an undo step");
        // The PVI stays put; the end moves to 130 and 101.7.
        assert_eq!((s.pvis()[1].station, s.pvis()[1].elevation), (100.0, 102.0));
        let (station, elevation) = s.grip_point(Grip::CurveLength { index: 1 }).unwrap();
        assert!((station - 130.0).abs() < 1e-9);
        assert!((elevation - 101.7).abs() < 1e-9, "{elevation}");

        // A drag to or past the PVI is refused; the preview stays where it
        // was.
        let e = s.drag(Grip::CurveLength { index: 1 }, (100.0, 0.0)).unwrap_err();
        assert!(e.contains("cannot pass its PVI"), "{e}");
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Parabola { length: Some(60.0), k: None }));

        // Commit: one undo step back to the 40 m curve.
        assert!(s.commit_drag());
        assert!(s.can_undo());
        assert!(s.dragging().is_none());
        assert!(!s.commit_drag(), "no drag is open");
        s.undo();
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Parabola { length: Some(40.0), k: None }));

        // Cancel restores the curve and leaves no step.
        s.drag(Grip::CurveLength { index: 1 }, (140.0, 0.0)).unwrap();
        assert!(s.cancel_drag());
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Parabola { length: Some(40.0), k: None }));
        assert!(!s.can_undo());

        // A drag that ends where it started is not a step.
        s.drag(Grip::CurveLength { index: 1 }, (130.0, 0.0)).unwrap();
        assert!(s.commit_drag());
        s.drag(Grip::CurveLength { index: 1 }, (130.0, 0.0)).unwrap();
        assert!(!s.commit_drag());
    }

    #[test]
    fn a_curve_length_drag_keeps_the_stored_curve_kind() {
        // K form: a 40 m curve on the 3 % grade change is K = 40 / 3.
        let mut d = data();
        d.pvis[1].curve = Some(VCurve::Parabola { length: None, k: Some(40.0 / 3.0) });
        let mut s = ProfileEditSession::open(&d).unwrap();
        let v = s.drag(Grip::CurveLength { index: 1 }, (130.0, 0.0)).unwrap();
        assert!((v.curve_length.unwrap() - 60.0).abs() < 1e-9, "{v:?}");
        match s.pvis()[1].curve {
            Some(VCurve::Parabola { length: None, k: Some(k) }) => assert!((k - 20.0).abs() < 1e-9, "{k}"),
            other => panic!("not K form: {other:?}"),
        }

        // Radius form: doubling the curve end's distance from the PVI
        // doubles the curve length, and the radius with it.
        let mut d = data();
        d.pvis[1].curve = Some(VCurve::Circular { length: None, radius: Some(1000.0) });
        let mut s = ProfileEditSession::open(&d).unwrap();
        let (end, _) = s.grip_point(Grip::CurveLength { index: 1 }).unwrap();
        let reach = end - 100.0;
        let v = s.drag(Grip::CurveLength { index: 1 }, (100.0 + 2.0 * reach, 0.0)).unwrap();
        assert!((v.curve_length.unwrap() - 4.0 * reach).abs() < 1e-9, "{v:?}");
        match s.pvis()[1].curve {
            Some(VCurve::Circular { length: None, radius: Some(r) }) => assert!((r - 2000.0).abs() < 1e-6, "{r}"),
            other => panic!("not radius form: {other:?}"),
        }

        // Unsymmetric: the end grip changes the out length only.
        let mut d = data();
        d.pvis[1].curve = Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 20.0 });
        let mut s = ProfileEditSession::open(&d).unwrap();
        let v = s.drag(Grip::CurveLength { index: 1 }, (135.0, 0.0)).unwrap();
        assert_eq!(v.curve_length, Some(65.0));
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 35.0 }));
        // A curve that would run into the next PVI is refused.
        let e = s.drag(Grip::CurveLength { index: 1 }, (250.0, 0.0)).unwrap_err();
        assert!(e.contains("overlaps"), "{e}");
        assert_eq!(s.pvis()[1].curve, Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 35.0 }));
    }

    #[test]
    fn a_pvi_drag_moves_the_pvi_and_its_curve_follows() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        let v = s.drag(Grip::Pvi { index: 1 }, (110.0, 103.0)).unwrap();
        assert_eq!(v, GripValues { station: Some(110.0), elevation: Some(103.0), curve_length: None });
        assert_eq!((s.pvis()[1].station, s.pvis()[1].elevation), (110.0, 103.0));
        // The 40 m curve follows: 90..130.
        let (station, _) = s.grip_point(Grip::CurveLength { index: 1 }).unwrap();
        assert!((station - 130.0).abs() < 1e-9);
        // A PVI can't pass its neighbour; the preview stays.
        let e = s.drag(Grip::Pvi { index: 1 }, (205.0, 103.0)).unwrap_err();
        assert!(e.contains("would pass the next PVI"), "{e}");
        assert_eq!(s.pvis()[1].station, 110.0);
        assert!(s.commit_drag());
        s.undo();
        assert_eq!((s.pvis()[1].station, s.pvis()[1].elevation), (100.0, 102.0));
    }

    #[test]
    fn every_tool_cancels_an_open_preview_first() {
        let fresh = || ProfileEditSession::open(&data()).unwrap();
        // The preview moves PVI 2 to 250; the tool must read the saved 200.
        let mut s = fresh();
        s.drag(Grip::Pvi { index: 2 }, (250.0, 101.0)).unwrap();
        s.move_pvi(2, 240.0, 101.0).unwrap();
        assert!(s.dragging().is_none());
        assert_eq!(s.pvis()[2].station, 240.0);
        // The insert lands between the restored 200 and 300.
        let mut s = fresh();
        s.drag(Grip::Pvi { index: 2 }, (250.0, 101.0)).unwrap();
        s.insert(230.0, 101.5).unwrap();
        assert!(s.dragging().is_none());
        assert_eq!(stations(&s), [0.0, 100.0, 200.0, 230.0, 300.0, 400.0]);
        // The delete removes the restored PVI 2 (station 200).
        let mut s = fresh();
        s.drag(Grip::Pvi { index: 2 }, (250.0, 101.0)).unwrap();
        s.delete(2).unwrap();
        assert!(s.dragging().is_none());
        assert_eq!(stations(&s), [0.0, 100.0, 300.0, 400.0]);
        // The curve tool reads the restored 40 m curve.
        let mut s = fresh();
        s.drag(Grip::Pvi { index: 2 }, (150.0, 101.0)).unwrap();
        s.set_curve(1, None).unwrap();
        assert!(s.dragging().is_none());
        assert_eq!(s.pvis()[2].station, 200.0);
        assert_eq!(s.pvis()[1].curve, None);
        // Undo cancels a preview; a new drag, then redo, cancels too.
        let mut s = fresh();
        s.drag(Grip::Pvi { index: 2 }, (250.0, 101.0)).unwrap();
        assert!(s.undo(), "undo cancels the preview and counts as the edit");
        assert!(s.dragging().is_none());
        assert_eq!(s.pvis()[2].station, 200.0);
        s.drag(Grip::Pvi { index: 2 }, (250.0, 101.0)).unwrap();
        assert!(!s.redo(), "redo cancels the preview and does nothing");
        assert!(s.dragging().is_none());
        assert_eq!(s.pvis()[2].station, 200.0);
    }

    #[test]
    fn the_changed_list_reports_added_removed_and_changed_pvis() {
        let mut s = ProfileEditSession::open(&data()).unwrap();
        assert!(s.changed_pvis().is_empty());
        // Remove PVI 2 (station 200).
        s.delete(2).unwrap();
        assert_eq!(s.changed_pvis(), vec![PviChange::Removed { saved: 2, pvi: Pvi::new(200.0, 101.0) }]);
        s.undo();
        // Move the first PVI 10 m on and 0.5 m up.
        s.move_pvi(0, 10.0, 100.5).unwrap();
        let changes = s.changed_pvis();
        assert_eq!(changes.len(), 1);
        let PviChange::Changed(d) = &changes[0] else { panic!("{changes:?}") };
        assert_eq!((d.saved, d.current), (0, 0));
        assert_eq!((d.before.station, d.after.station), (0.0, 10.0));
        assert_eq!((d.before.elevation, d.after.elevation), (100.0, 100.5));
        assert_eq!(changes[0].saved_index(), Some(0));
        s.undo();
        // Delete the first PVI: the new first loses its 40 m curve, and the
        // list is in station order.
        s.delete(0).unwrap();
        let changes = s.changed_pvis();
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert_eq!(changes[0], PviChange::Removed { saved: 0, pvi: Pvi::new(0.0, 100.0) });
        assert_eq!(changes[0].to_string(), "PVI 0 (station 0.000): removed");
        let PviChange::Changed(d) = &changes[1] else { panic!("{changes:?}") };
        assert_eq!((d.saved, d.current), (1, 0));
        assert!(d.before.curve.is_some() && d.after.curve.is_none());
        assert_eq!(changes[1].to_string(), "PVI 1 (station 100.000): curve changed");
        assert_eq!(changes[1].saved_index(), Some(1));
        // Undo clears the list.
        s.undo();
        assert!(s.changed_pvis().is_empty());
    }
}
