// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing an assembly file by its pieces (F4, user 2026-11-19: "make it
//! dynamic and easy"): swap a piece's subassembly, insert a piece at a
//! point (pushing the outer pieces out), re-attach a piece with what hangs
//! off it, reorder, and copy one side onto the other. Each edit returns the
//! new file; swap and insert also list the attachments they could only
//! guess, for the composer's Check strip. The placed points and shapes of
//! each piece are given for hit-testing in the composer's view.

use super::*;

/// One placed point of a piece: its name in the subassembly, the name it
/// gets in the assembly (`ETW_R`), and its first code.
#[derive(Debug, Clone, PartialEq)]
pub struct PiecePoint {
    pub local: String,
    pub placed: String,
    pub code: Option<String>,
}

/// The placed names of one piece and of its mirrored copy (empty when it
/// has none).
#[derive(Debug, Clone, PartialEq)]
pub struct PieceNames {
    pub side: Side,
    pub own: Vec<PiecePoint>,
    pub mirrored: Vec<PiecePoint>,
}

impl PieceNames {
    /// Whether `placed` is one of this piece's points: `Some(false)` its
    /// own, `Some(true)` its mirrored copy's.
    fn owns(&self, placed: &str) -> Option<bool> {
        if self.own.iter().any(|p| p.placed == placed) {
            Some(false)
        } else if self.mirrored.iter().any(|p| p.placed == placed) {
            Some(true)
        } else {
            None
        }
    }
}

/// An attachment an edit could not carry over by name or code: piece
/// `piece` (counted from 1) attached to `was`, now attaches to `now` (the
/// new piece's outermost point), or is left as it was when `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct Unmatched {
    pub piece: usize,
    pub was: String,
    pub now: Option<String>,
}

/// An edited file, what it could only guess, and why it doesn't resolve
/// yet when it doesn't (the composer shows both and keeps editing).
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyEdit {
    pub file: AssemblyFile,
    pub unmatched: Vec<Unmatched>,
    pub problem: Option<String>,
}

/// One piece placed, for hit-testing: its points, links and shapes in
/// section coordinates (offset, height).
#[derive(Debug, Clone, PartialEq)]
pub struct PieceGeometry {
    /// Index in the file (from 0).
    pub piece: usize,
    pub mirrored: bool,
    pub side: Side,
    pub points: Vec<(String, f64, f64)>,
    pub links: Vec<[(f64, f64); 2]>,
    pub shapes: Vec<Vec<(f64, f64)>>,
}

fn other(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}

/// `subs` with `extra` in it (replacing one of the same name).
fn with_sub(subs: &[Subassembly], extra: &Subassembly) -> Vec<Subassembly> {
    let mut out: Vec<Subassembly> = subs.iter().filter(|s| !s.name.eq_ignore_ascii_case(&extra.name)).cloned().collect();
    out.push(extra.clone());
    out
}

impl AssemblyFile {
    /// The placed names of each piece, in order, as [`Self::resolve_slots`]
    /// names them.
    pub fn piece_names(&self, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<Vec<PieceNames>> {
        let mut used = vec![ORIGIN.to_owned()];
        let mut mirrored_of: HashMap<String, String> = HashMap::new();
        let mut out = Vec::with_capacity(self.pieces.len());
        for (i, piece) in self.pieces.iter().enumerate() {
            let n = i + 1;
            let sub = find_subassembly(subassemblies, &piece.subassembly)?;
            let checked = sub.checked(&piece.values).map_err(|e| crate::Error(format!("Piece {n} ('{}'): {e}", sub.name)))?;
            let attach = piece.attach.as_deref().unwrap_or(ORIGIN);
            let side = piece.side.unwrap_or(sub.side);
            let list = |names: &HashMap<String, String>| -> Vec<PiecePoint> {
                checked
                    .points
                    .iter()
                    .filter(|p| !p.auxiliary)
                    .filter_map(|p| Some(PiecePoint { local: p.name.clone(), placed: names.get(&p.name)?.clone(), code: p.codes.iter().map(|c| c.trim()).find(|c| !c.is_empty()).map(str::to_owned) }))
                    .collect()
            };
            let (_, names) = build_component("", &checked, side, attach, &mut used, codes);
            let own = list(&names);
            let mut mirrored = Vec::new();
            if piece.mirror {
                let copy_attach = mirrored_of.get(attach).cloned().unwrap_or_else(|| attach.to_owned());
                let (_, copy_names) = build_component("", &checked, other(side), &copy_attach, &mut used, codes);
                for (local, placed) in &names {
                    if let Some(c) = copy_names.get(local) {
                        mirrored_of.insert(placed.clone(), c.clone());
                    }
                }
                mirrored = list(&copy_names);
            }
            out.push(PieceNames { side, own, mirrored });
        }
        Ok(out)
    }

    /// Which piece each piece attaches to (index), `None` for the origin
    /// or a point no piece before it has.
    fn owners(names: &[PieceNames], file: &AssemblyFile) -> Vec<Option<usize>> {
        file.pieces
            .iter()
            .enumerate()
            .map(|(j, p)| {
                let a = p.attach.as_deref()?;
                (0..j).rev().find(|&k| names[k].owns(a).is_some())
            })
            .collect()
    }

    /// Piece `i` and every piece hanging off it, in file order.
    fn with_dependents(owners: &[Option<usize>], i: usize) -> Vec<usize> {
        let mut out = vec![i];
        for j in i + 1..owners.len() {
            if owners[j].is_some_and(|k| out.contains(&k)) {
                out.push(j);
            }
        }
        out
    }

    /// Placed offset of every point and whether it is under the finished
    /// top, with no ground (a daylight may leave some out).
    fn offsets(&self, subs: &[Subassembly], codes: &PCodeLibrary) -> HashMap<String, (f64, bool)> {
        self.resolve_with(subs, codes)
            .and_then(|a| a.place(None))
            .map(|p| p.points.iter().enumerate().map(|(i, (n, x, _))| (n.clone(), (*x, p.below.get(i).copied().unwrap_or(false)))).collect())
            .unwrap_or_default()
    }

    /// The outermost of `points` (largest offset either way); of several
    /// that far out, one on the finished top (a lane's edge, not the
    /// bottom of its pavement under it), the last of those. The last
    /// point when none was placed.
    fn outermost(points: &[PiecePoint], offsets: &HashMap<String, (f64, bool)>) -> Option<String> {
        points
            .iter()
            .filter_map(|p| offsets.get(&p.placed).map(|(x, below)| (p, x.abs(), !below)))
            .max_by(|a, b| if (a.1 - b.1).abs() < 1e-9 { a.2.cmp(&b.2) } else { a.1.total_cmp(&b.1) })
            .map(|(p, ..)| p.placed.clone())
            .or_else(|| points.last().map(|p| p.placed.clone()))
    }

    /// After an edit, give every piece's attachment the name its point has
    /// now. Placed names are numbered by what comes before them (`EOP_R`,
    /// `EOP_R2`…), so a swapped, inserted or moved piece can rename the
    /// points of the pieces after it; an attachment left with the old name
    /// would land on another piece's point, or on none.
    ///
    /// `old_names` are the names before the edit; `origin[j]` is the index
    /// piece `j` had then (`None`: new). Pieces in `settled` already carry
    /// a new name (the edit chose it) and are left alone.
    fn follow_names(&mut self, old_names: &[PieceNames], origin: &[Option<usize>], settled: &[usize], subs: &[Subassembly], codes: &PCodeLibrary) -> Result<()> {
        let new_names = self.piece_names(subs, codes)?;
        for j in 0..self.pieces.len() {
            if settled.contains(&j) {
                continue;
            }
            let Some(a) = self.pieces[j].attach.clone() else { continue };
            let Some((k, copy)) = (0..old_names.len()).find_map(|k| old_names[k].owns(&a).map(|c| (k, c))) else { continue };
            let Some(nk) = origin.iter().position(|o| *o == Some(k)) else { continue };
            let list = |n: &PieceNames| -> Vec<PiecePoint> { if copy { n.mirrored.clone() } else { n.own.clone() } };
            let Some(local) = list(&old_names[k]).into_iter().find(|p| p.placed == a).map(|p| p.local) else { continue };
            if let Some(p) = list(&new_names[nk]).into_iter().find(|p| p.local == local) {
                self.pieces[j].attach = Some(p.placed);
            }
        }
        Ok(())
    }

    fn problem(&self, subs: &[Subassembly], codes: &PCodeLibrary) -> Option<String> {
        self.resolve_with(subs, codes).err().map(|e| e.to_string())
    }

    /// Swap piece `i`'s subassembly for `new` (F4 D1/D2): the side, attach
    /// point and mirror stay; values the new one has a parameter for (by
    /// name, ignoring case) are carried over. Pieces attached to the old
    /// piece's points re-attach to the new piece's point with the same
    /// name, else the same code, else its outermost point (listed).
    pub fn swap(&self, i: usize, new: &Subassembly, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<AssemblyEdit> {
        let Some(old) = self.pieces.get(i) else { return err(format!("There is no piece {}", i + 1)) };
        let old_names = self.piece_names(subassemblies, codes)?;
        let subs = with_sub(subassemblies, new);
        let values = old
            .values
            .iter()
            .filter_map(|v| new.parameters.iter().find(|p| p.name.eq_ignore_ascii_case(&v.name)).map(|p| Parameter { name: p.name.clone(), ..v.clone() }))
            .collect();
        let mut file = self.clone();
        file.pieces[i] = Piece { subassembly: new.name.clone(), side: old.side, attach: old.attach.clone(), values, mirror: old.mirror };
        let prefix = AssemblyFile { pieces: file.pieces[..=i].to_vec(), ..file.clone() };
        let new_names = prefix.piece_names(&subs, codes)?;
        let offsets = prefix.offsets(&subs, codes);
        let mut unmatched = Vec::new();
        let mut settled = Vec::new();
        for j in i + 1..file.pieces.len() {
            let Some(a) = file.pieces[j].attach.clone() else { continue };
            let Some(copy) = old_names[i].owns(&a) else { continue };
            settled.push(j);
            let was = (if copy { &old_names[i].mirrored } else { &old_names[i].own }).iter().find(|p| p.placed == a).cloned();
            let target = if copy { &new_names[i].mirrored } else { &new_names[i].own };
            let by_name = was.as_ref().and_then(|w| target.iter().find(|p| p.local == w.local));
            let by_code = was.as_ref().and_then(|w| w.code.as_ref()).and_then(|c| target.iter().find(|p| p.code.as_ref().is_some_and(|d| d.eq_ignore_ascii_case(c))));
            match by_name.or(by_code) {
                Some(p) => file.pieces[j].attach = Some(p.placed.clone()),
                None => {
                    let now = Self::outermost(target, &offsets);
                    if let Some(n) = &now {
                        file.pieces[j].attach = Some(n.clone());
                    }
                    unmatched.push(Unmatched { piece: j + 1, was: a, now });
                }
            }
        }
        // The pieces after it that hang off other pieces follow their
        // points' new names. A file that doesn't name its pieces yet is
        // told by `problem`.
        let origin: Vec<Option<usize>> = (0..file.pieces.len()).map(Some).collect();
        let _ = file.follow_names(&old_names, &origin, &settled, &subs, codes);
        let problem = file.problem(&subs, codes);
        Ok(AssemblyEdit { file, unmatched, problem })
    }

    /// Insert `new` at placed point `at` (`Origin` for the centreline) on
    /// `side` (default: the side of the point's piece, else the new
    /// subassembly's own). Pieces on that side that attached to `at`
    /// re-attach to the new piece's outermost point (F4 D5, Civil 3D's
    /// insert), listed. It is mirrored when `at` is a point of a mirrored
    /// piece's own side.
    pub fn insert(&self, at: &str, new: &Subassembly, side: Option<Side>, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<AssemblyEdit> {
        let names = self.piece_names(subassemblies, codes)?;
        let origin = at.eq_ignore_ascii_case(ORIGIN);
        let owner = if origin { None } else { Some((0..names.len()).rev().find_map(|k| names[k].owns(at).map(|c| (k, c))).ok_or_else(|| crate::Error(format!("No piece places a point '{at}'")))?) };
        let side = side.unwrap_or(match owner {
            Some((k, copy)) => if copy { other(names[k].side) } else { names[k].side },
            None => new.side,
        });
        let mirror = owner.is_some_and(|(k, copy)| !copy && self.pieces[k].mirror);
        let index = owner.map_or(0, |(k, _)| k + 1);
        let subs = with_sub(subassemblies, new);
        let mut file = self.clone();
        let piece = Piece { subassembly: new.name.clone(), side: Some(side), attach: (!origin).then(|| at.to_owned()), values: Vec::new(), mirror };
        file.pieces.insert(index, piece);
        let prefix = AssemblyFile { pieces: file.pieces[..=index].to_vec(), ..file.clone() };
        let new_names = prefix.piece_names(&subs, codes)?;
        let offsets = prefix.offsets(&subs, codes);
        let outer = Self::outermost(&new_names[index].own, &offsets);
        let mut unmatched = Vec::new();
        let mut settled = vec![index];
        for j in index + 1..file.pieces.len() {
            let attach = file.pieces[j].attach.as_deref().unwrap_or(ORIGIN);
            // Pieces before the insert keep their names (and so their side).
            let their_side = names[j - 1].side;
            if !attach.eq_ignore_ascii_case(at) || their_side != side {
                continue;
            }
            if let Some(o) = &outer {
                file.pieces[j].attach = Some(o.clone());
                settled.push(j);
            }
            unmatched.push(Unmatched { piece: j + 1, was: at.to_owned(), now: outer.clone() });
        }
        // The pieces after the new one follow their points' new names.
        let origin: Vec<Option<usize>> = (0..file.pieces.len())
            .map(|j| match j {
                j if j < index => Some(j),
                j if j == index => None,
                j => Some(j - 1),
            })
            .collect();
        let _ = file.follow_names(&names, &origin, &settled, &subs, codes);
        let problem = file.problem(&subs, codes);
        Ok(AssemblyEdit { file, unmatched, problem })
    }

    /// Attach piece `i` to placed point `to` instead (`Origin` for the
    /// centreline), with what hangs off it. When `to` belongs to a piece
    /// after it, the piece and its dependents move to just after that
    /// piece. A point of the piece itself or of what hangs off it is
    /// refused.
    pub fn reattach(&self, i: usize, to: &str, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<AssemblyFile> {
        if i >= self.pieces.len() {
            return err(format!("There is no piece {}", i + 1));
        }
        let names = self.piece_names(subassemblies, codes)?;
        let owners = Self::owners(&names, self);
        let block = Self::with_dependents(&owners, i);
        let origin = to.eq_ignore_ascii_case(ORIGIN);
        let owner = if origin { None } else { Some((0..names.len()).find(|&k| names[k].owns(to).is_some()).ok_or_else(|| crate::Error(format!("No piece places a point '{to}'")))?) };
        if let Some(k) = owner.filter(|k| block.contains(k)) {
            return err(format!("Piece {} can't attach to '{to}': that point is on piece {}, which hangs off it", i + 1, k + 1));
        }
        let mut file = self.clone();
        file.pieces[i].attach = (!origin).then(|| to.to_owned());
        if let Some(k) = owner.filter(|&k| k > i) {
            let rest: Vec<usize> = (0..file.pieces.len()).filter(|j| !block.contains(j)).collect();
            let at = rest.iter().position(|j| *j == k).expect("the owner stays") + 1;
            let mut order = rest;
            for (n, j) in block.iter().enumerate() {
                order.insert(at + n, *j);
            }
            file.pieces = order.iter().map(|&j| file.pieces[j].clone()).collect();
            // The move renumbers point names: every attachment follows
            // (the piece's own new one too: `to` is a name from before).
            let from: Vec<Option<usize>> = order.into_iter().map(Some).collect();
            file.follow_names(&names, &from, &[], subassemblies, codes)?;
        }
        Ok(file)
    }

    /// Move piece `from` to position `to` (both from 0). Refused when a
    /// piece would come before the piece it attaches to.
    pub fn reorder(&self, from: usize, to: usize, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<AssemblyFile> {
        let n = self.pieces.len();
        if from >= n || to >= n {
            return err(format!("There is no piece {}", from.max(to) + 1));
        }
        let names = self.piece_names(subassemblies, codes)?;
        let owners = Self::owners(&names, self);
        let mut order: Vec<usize> = (0..n).collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        for (pos, &j) in order.iter().enumerate() {
            if let Some(k) = owners[j] {
                if order.iter().position(|&x| x == k).is_some_and(|kp| kp > pos) {
                    return err(format!(
                        "Piece {} ('{}') attaches to a point of piece {} ('{}'), so it can't come before it",
                        j + 1,
                        self.pieces[j].subassembly,
                        k + 1,
                        self.pieces[k].subassembly
                    ));
                }
            }
        }
        let mut file = AssemblyFile { pieces: order.iter().map(|&j| self.pieces[j].clone()).collect(), ..self.clone() };
        // The new order renumbers point names: every attachment follows.
        let from: Vec<Option<usize>> = order.into_iter().map(Some).collect();
        file.follow_names(&names, &from, &[], subassemblies, codes)?;
        Ok(file)
    }

    /// Remove piece `i`. A later piece attached to one of its points takes
    /// the removed piece's own attach point, so the stack closes up; every
    /// other attachment follows its point's new name (removing a piece
    /// renumbers the names of later points, `EOP_R2` becoming `EOP_R`).
    /// Returns the file and the (new) indices of the pieces that moved to
    /// the removed piece's attach point.
    pub fn remove(&self, i: usize, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<(AssemblyFile, Vec<usize>)> {
        let Some(removed) = self.pieces.get(i) else { return err(format!("There is no piece {}", i + 1)) };
        let names = self.piece_names(subassemblies, codes)?;
        let mut file = self.clone();
        file.pieces.remove(i);
        let origin: Vec<Option<usize>> = (0..self.pieces.len()).filter(|&j| j != i).map(Some).collect();
        let mut settled = Vec::new();
        for (j, piece) in file.pieces.iter_mut().enumerate().skip(i) {
            if piece.attach.as_ref().is_some_and(|a| names[i].owns(a).is_some()) {
                piece.attach = removed.attach.clone();
                settled.push(j);
            }
        }
        file.follow_names(&names, &origin, &settled, subassemblies, codes)?;
        Ok((file, settled))
    }

    /// Copy every piece on side `from` to the other side (F4 D9): pieces on
    /// `from` are mirrored, and pieces that stood only on the other side
    /// are removed with what hangs off them. A piece placed on the other
    /// side and mirrored onto `from` is turned round, so its `from` copy
    /// stays where it is.
    pub fn mirror_side(&self, from: Side, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<AssemblyFile> {
        let names = self.piece_names(subassemblies, codes)?;
        let owners = Self::owners(&names, self);
        // Placed own name ↔ mirrored copy name, for turning a piece round.
        let mut swap_name: HashMap<String, String> = HashMap::new();
        for pn in &names {
            for (a, b) in pn.own.iter().zip(&pn.mirrored) {
                swap_name.insert(a.placed.clone(), b.placed.clone());
                swap_name.insert(b.placed.clone(), a.placed.clone());
            }
        }
        let mut drop = Vec::new();
        let mut pieces = self.pieces.clone();
        for (j, p) in pieces.iter_mut().enumerate() {
            if names[j].side == from {
                p.mirror = true;
            } else if p.mirror {
                p.side = Some(from);
                p.attach = p.attach.as_ref().map(|a| swap_name.get(a).cloned().unwrap_or_else(|| a.clone()));
            } else {
                drop.extend(Self::with_dependents(&owners, j));
            }
        }
        let pieces: Vec<Piece> = pieces.into_iter().enumerate().filter(|(j, _)| !drop.contains(j)).map(|(_, p)| p).collect();
        if pieces.is_empty() {
            return err("Nothing is on that side to mirror");
        }
        let file = AssemblyFile { pieces, ..self.clone() };
        // The turned pieces now name their points from the other side;
        // re-read the names so the pieces after them still find theirs.
        let renamed = file.piece_names(subassemblies, codes)?;
        let mut file = file;
        for j in 0..file.pieces.len() {
            let Some(a) = file.pieces[j].attach.clone() else { continue };
            if (0..j).any(|k| renamed[k].owns(&a).is_some()) {
                continue;
            }
            if let Some(b) = swap_name.get(&a).filter(|b| (0..j).any(|k| renamed[k].owns(b).is_some())) {
                file.pieces[j].attach = Some(b.clone());
            }
        }
        Ok(file)
    }

    /// Each placed piece (and mirrored copy) with its points, links and
    /// shapes, placed with no ground, for hit-testing in the composer.
    pub fn piece_geometry(&self, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<Vec<PieceGeometry>> {
        let names = self.piece_names(subassemblies, codes)?;
        let assembly = self.resolve_with(subassemblies, codes)?;
        let placed = assembly.place(None)?;
        let at = |n: &str| placed.get(n);
        let mut out = Vec::new();
        let mut c = 0;
        for (i, pn) in names.iter().enumerate() {
            for (mirrored, list, side) in [(false, &pn.own, pn.side), (true, &pn.mirrored, other(pn.side))] {
                if mirrored && !self.pieces[i].mirror {
                    continue;
                }
                let comp = &assembly.components[c];
                c += 1;
                let points = list.iter().filter_map(|p| at(&p.placed).map(|(x, y)| (p.placed.clone(), x, y))).collect();
                let links = comp.links.iter().filter_map(|[a, b]| Some([at(a)?, at(b)?])).collect();
                let shapes = placed
                    .shapes
                    .iter()
                    .zip(&placed.shape_info)
                    .filter(|(_, info)| info.piece == comp.name)
                    .map(|((_, _, ring), _)| ring.clone())
                    .collect();
                out.push(PieceGeometry { piece: i, mirrored, side, points, links, shapes });
            }
        }
        Ok(out)
    }
}

/// What a drag handle changes (F4 D6): found by nudging the parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleKind {
    /// The piece's outer point moves sideways (a square at it).
    Width,
    /// It turns about the inner point (a triangle).
    Slope,
    /// It moves up or down as a whole (a diamond).
    Depth,
}

/// A drag handle of one piece: the numeric parameter it changes, where it
/// sits (the point the parameter moves most), its value now, and how far
/// that point moves per unit of the parameter (offset, height).
#[derive(Debug, Clone, PartialEq)]
pub struct ParamHandle {
    pub piece: usize,
    pub param: String,
    pub kind: HandleKind,
    pub point: String,
    pub at: (f64, f64),
    pub value: f64,
    pub per_unit: (f64, f64),
}

impl ParamHandle {
    /// The value after dragging the handle by `drag` (section metres):
    /// the part of the drag along the way the point moves, snapped to
    /// 0.05 m or 0.5 % (`fine`: 0.001 m or 0.01 %) (F4 D7).
    pub fn dragged(&self, drag: (f64, f64), fine: bool) -> f64 {
        let (vx, vy) = self.per_unit;
        let len2 = vx * vx + vy * vy;
        if len2 <= 0.0 {
            return self.value;
        }
        let raw = self.value + (drag.0 * vx + drag.1 * vy) / len2;
        let step = match (self.kind, fine) {
            (HandleKind::Slope, false) => 0.5,
            (HandleKind::Slope, true) => 0.01,
            (_, false) => 0.05,
            (_, true) => 0.001,
        };
        let v = (raw / step).round() * step;
        // Keep the decimals of the step, not float noise.
        (v * 1000.0).round() / 1000.0
    }
}

/// A piece's numeric value for `name`: its own, else the subassembly's;
/// `None` for an expression or a non-number.
fn number_of(piece: &Piece, sub: &Subassembly, name: &str) -> Option<f64> {
    let own = piece.values.iter().find(|v| v.name.eq_ignore_ascii_case(name)).map(|v| &v.value);
    let def = sub.parameters.iter().find(|p| p.name.eq_ignore_ascii_case(name)).map(|p| &p.value);
    match own.or(def)? {
        ParameterValue::Number(v) => Some(*v),
        _ => None,
    }
}

/// `file` with piece `i`'s value `name` set to `v`.
fn with_value(file: &AssemblyFile, i: usize, name: &str, v: f64) -> AssemblyFile {
    let mut f = file.clone();
    let values = &mut f.pieces[i].values;
    match values.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name)) {
        Some(p) => p.value = ParameterValue::Number(v),
        None => values.push(Parameter::new(name.to_owned(), ParameterValue::Number(v))),
    }
    f
}

impl AssemblyFile {
    /// Piece `i`'s drag handles (F4.5 / D6): each numeric parameter that
    /// moves one of the piece's own points when nudged, classed by how the
    /// point moves (a % or deg unit is always a slope). Placed with no
    /// ground, so a daylight's slopes have none. Others stay in the table.
    pub fn handles(&self, i: usize, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<Vec<ParamHandle>> {
        let Some(piece) = self.pieces.get(i) else { return err(format!("There is no piece {}", i + 1)) };
        let sub = find_subassembly(subassemblies, &piece.subassembly)?;
        let names = self.piece_names(subassemblies, codes)?;
        let own: Vec<String> = names[i].own.iter().map(|p| p.placed.clone()).collect();
        let place = |f: &AssemblyFile| -> Option<HashMap<String, (f64, f64)>> {
            let placed = f.resolve_with(subassemblies, codes).ok()?.place(None).ok()?;
            Some(own.iter().filter_map(|n| placed.get(n).map(|xy| (n.clone(), xy))).collect())
        };
        let Some(base) = place(self) else { return Ok(Vec::new()) };
        const NUDGE: f64 = 0.01;
        let mut out = Vec::new();
        for p in sub.parameters.iter().filter(|p| p.kind == ParamType::Number) {
            let Some(value) = number_of(piece, sub, &p.name) else { continue };
            let Some(moved) = place(&with_value(self, i, &p.name, value + NUDGE)) else { continue };
            // The point it moves most; among those moving as much, the
            // farthest out, then the highest (the handle sits on top).
            let moving: Vec<_> = own
                .iter()
                .filter_map(|n| {
                    let (a, b) = (base.get(n)?, moved.get(n)?);
                    let d = (b.0 - a.0, b.1 - a.1);
                    let len = d.0.hypot(d.1);
                    (len > 1e-9).then_some((n, *a, d, len))
                })
                .collect();
            let most = moving.iter().map(|m| m.3).fold(0.0, f64::max);
            let best = moving
                .into_iter()
                .filter(|m| m.3 >= most * (1.0 - 1e-6))
                .max_by(|x, y| x.1 .0.abs().total_cmp(&y.1 .0.abs()).then(x.1 .1.total_cmp(&y.1 .1)));
            let Some((point, at, d, _)) = best else { continue };
            let kind = match p.unit {
                NumberUnit::Slope | NumberUnit::Angle => HandleKind::Slope,
                _ if d.0.abs() >= d.1.abs() => HandleKind::Width,
                // A translation moves it by about the nudge; a turn about an
                // inner point by the nudge times the run over 100.
                _ if d.1.abs() >= 0.5 * NUDGE => HandleKind::Depth,
                _ => HandleKind::Slope,
            };
            out.push(ParamHandle { piece: i, param: p.name.clone(), kind, point: point.clone(), at, value, per_unit: (d.0 / NUDGE, d.1 / NUDGE) });
        }
        Ok(out)
    }

    /// `self` with piece `i`'s numeric value `name` set to `v` (a handle
    /// drag's write).
    pub fn with_piece_value(&self, i: usize, name: &str, v: f64) -> AssemblyFile {
        with_value(self, i, name, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::starter;

    fn codes() -> PCodeLibrary {
        PCodeLibrary::default()
    }

    fn lib() -> Vec<Subassembly> {
        starter::subassemblies()
    }

    fn sub(name: &str) -> Subassembly {
        lib().into_iter().find(|s| s.name == name).unwrap()
    }

    /// A curb variant: same points, one renamed, an extra parameter.
    fn curb_b() -> Subassembly {
        let mut s = sub("Curb");
        s.name = "Curb B".into();
        s.parameters.push(Parameter::new("Batter", ParameterValue::Number(0.0)));
        s
    }

    fn attaches(f: &AssemblyFile) -> Vec<(String, Option<String>)> {
        f.pieces.iter().map(|p| (p.subassembly.clone(), p.attach.clone())).collect()
    }

    #[test]
    fn names_follow_resolve() {
        let f = starter::basic_road();
        let names = f.piece_names(&lib(), &codes()).unwrap();
        assert_eq!(names.len(), 3);
        assert!(names[0].own.iter().any(|p| p.placed == "EOP_R"));
        assert!(names[0].mirrored.iter().any(|p| p.placed == "EOP_L"));
        assert!(names[1].own.iter().any(|p| p.placed == "ShoulderEdge_R"));
        assert_eq!(names[1].side, Side::Right);
    }

    #[test]
    fn swapping_the_shoulder_for_a_curb_reattaches_the_daylight_and_keeps_values() {
        let mut f = starter::basic_road();
        f.pieces[1].values = vec![Parameter::new("Width", ParameterValue::Number(2.0))];
        // Swap the shoulder for a curb: the daylight attached to the
        // shoulder edge has no point of that name or code on a curb, so it
        // goes to the curb's outermost point and is listed.
        let e = f.swap(1, &sub("Curb"), &lib(), &codes()).unwrap();
        assert_eq!(e.file.pieces[1].subassembly, "Curb");
        assert_eq!((e.file.pieces[1].side, e.file.pieces[1].attach.as_deref(), e.file.pieces[1].mirror), (Some(Side::Right), Some("EOP_R"), true));
        assert!(e.file.pieces[1].values.is_empty(), "the curb has no Width");
        assert_eq!(e.unmatched.len(), 1);
        assert_eq!(e.unmatched[0].piece, 3);
        assert_eq!(e.unmatched[0].was, "ShoulderEdge_R");
        let now = e.unmatched[0].now.clone().unwrap();
        assert_eq!(e.file.pieces[2].attach.as_deref(), Some(now.as_str()));
        assert_eq!(now, "CurbBackBottom_R", "the curb's outermost point");
        assert!(e.problem.is_none(), "{:?}", e.problem);
        assert_eq!(f.pieces[1].subassembly, "Shoulder", "the original is untouched");
    }

    #[test]
    fn swapping_a_curb_for_its_variant_matches_by_name() {
        let f = AssemblyFile { pieces: vec![starter::sample().pieces[0].clone(), starter::sample().pieces[1].clone(), Piece { subassembly: "Shoulder".into(), side: Some(Side::Right), attach: Some("CurbBackBottom_R".into()), values: vec![], mirror: true }], ..starter::sample() };
        let mut subs = lib();
        subs.push(curb_b());
        let e = f.swap(1, &curb_b(), &subs, &codes()).unwrap();
        assert!(e.unmatched.is_empty(), "{:?}", e.unmatched);
        assert_eq!(e.file.pieces[2].attach.as_deref(), Some("CurbBackBottom_R"));
        assert!(e.problem.is_none(), "{:?}", e.problem);
        let e = f.swap(7, &curb_b(), &subs, &codes());
        assert!(e.is_err());
    }

    #[test]
    fn inserting_a_curb_after_the_lane_pushes_the_shoulder_out() {
        let f = starter::basic_road();
        let e = f.insert("EOP_R", &sub("Curb"), None, &lib(), &codes()).unwrap();
        assert_eq!(
            attaches(&e.file),
            [
                ("Lane".to_string(), None),
                ("Curb".to_string(), Some("EOP_R".to_string())),
                ("Shoulder".to_string(), Some("CurbBackBottom_R".to_string())),
                ("Daylight".to_string(), Some("ShoulderEdge_R".to_string())),
            ]
        );
        assert!(e.file.pieces[1].mirror, "inserted on a mirrored piece's own side: mirrored too");
        assert_eq!(e.unmatched, [Unmatched { piece: 3, was: "EOP_R".into(), now: Some("CurbBackBottom_R".into()) }]);
        assert!(e.problem.is_none(), "{:?}", e.problem);
        // The left side follows through the mirror.
        let p = e.file.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert!(p.get("CurbBackBottom_L").is_some() && p.get("ShoulderEdge_L").is_some());
        assert!(f.insert("Nowhere", &sub("Curb"), None, &lib(), &codes()).is_err());
    }

    #[test]
    fn inserting_at_a_free_point_just_attaches() {
        let f = starter::basic_road();
        let e = f.insert("Daylight_R", &sub("Curb"), None, &lib(), &codes());
        // The daylight's point is only placed with ground, but it is named.
        let e = e.unwrap();
        assert!(e.unmatched.is_empty());
        assert_eq!(e.file.pieces.len(), 4);
        assert_eq!(e.file.pieces[3].attach.as_deref(), Some("Daylight_R"));
    }

    #[test]
    fn reattach_moves_the_piece_with_its_dependents() {
        // Lane, Shoulder (on the lane), Daylight (on the shoulder), Curb (on the lane).
        let mut f = starter::basic_road();
        f.pieces.push(Piece { subassembly: "Curb".into(), side: Some(Side::Right), attach: Some("EOP_R".into()), values: vec![], mirror: true });
        // The shoulder onto the curb's back: it and the daylight move after the curb.
        let g = f.reattach(1, "CurbBackBottom_R", &lib(), &codes()).unwrap();
        assert_eq!(
            attaches(&g),
            [
                ("Lane".to_string(), None),
                ("Curb".to_string(), Some("EOP_R".to_string())),
                ("Shoulder".to_string(), Some("CurbBackBottom_R".to_string())),
                ("Daylight".to_string(), Some("ShoulderEdge_R".to_string())),
            ]
        );
        g.resolve_with(&lib(), &codes()).unwrap();
        let e = f.reattach(1, "Daylight_R", &lib(), &codes()).unwrap_err();
        assert!(e.to_string().contains("hangs off it"), "{e}");
        let o = f.reattach(3, "Origin", &lib(), &codes()).unwrap();
        assert_eq!(o.pieces[3].attach, None);
    }

    #[test]
    fn reorder_refuses_a_piece_before_its_owner() {
        let f = starter::basic_road();
        let e = f.reorder(2, 0, &lib(), &codes()).unwrap_err();
        assert!(e.to_string().contains("can't come before it"), "{e}");
        let mut g = starter::sample();
        g.pieces.push(Piece { subassembly: "Shoulder".into(), side: Some(Side::Right), attach: Some("EOP_R".into()), values: vec![], mirror: false });
        let h = g.reorder(2, 1, &lib(), &codes()).unwrap();
        assert_eq!(h.pieces[1].subassembly, "Shoulder");
        h.resolve_with(&lib(), &codes()).unwrap();
    }

    fn right(sub: &str, attach: Option<&str>, width: Option<f64>) -> Piece {
        Piece { subassembly: sub.into(), side: Some(Side::Right), attach: attach.map(str::to_owned), values: width.map(|w| Parameter::new("Width", ParameterValue::Number(w))).into_iter().collect(), mirror: false }
    }

    /// Review F4: a piece's placed names are numbered by what comes before
    /// it (`EOP_R`, `EOP_R2`…), so an edit that adds, removes or moves a
    /// point name renames the points of later pieces. Pieces attached to
    /// those must follow the point, not keep the old name (which now is
    /// another piece's point).
    #[test]
    fn a_swap_that_renames_later_points_keeps_their_pieces_attached() {
        // Lane, Curb, Lane (EOP_R2), Shoulder on the second lane's edge.
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Curb", Some("EOP_R"), None), right("Lane", Some("CurbBackBottom_R"), None), right("Shoulder", Some("EOP_R2"), None)], ..starter::sample() };
        let before = f.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert!(before.get("EOP_R2").is_some());
        // The curb becomes a lane: it places EOP_R2 now, the last lane EOP_R3.
        let e = f.swap(1, &sub("Lane"), &lib(), &codes()).unwrap();
        assert_eq!(e.file.pieces[2].attach.as_deref(), Some("EOP_R2"), "the lane that hung off the curb: the new piece's outermost point");
        assert_eq!(e.file.pieces[3].attach.as_deref(), Some("EOP_R3"), "the shoulder stays on the last lane's edge");
        assert!(e.problem.is_none(), "{:?}", e.problem);
        let p = e.file.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert!(p.get("ShoulderEdge_R").unwrap().0 > p.get("EOP_R3").unwrap().0, "outside the last lane");
    }

    #[test]
    fn an_insert_that_renames_later_points_keeps_their_pieces_attached() {
        // Lane, Lane (EOP_R2), Shoulder on the second lane.
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Lane", Some("EOP_R"), None), right("Shoulder", Some("EOP_R2"), None)], ..starter::sample() };
        // A lane dropped on the centreline pushes the first lane out.
        let e = f.insert("Origin", &sub("Lane"), Some(Side::Right), &lib(), &codes()).unwrap();
        assert_eq!(
            attaches(&e.file),
            [
                ("Lane".to_string(), None),
                ("Lane".to_string(), Some("EOP_R".to_string())),
                ("Lane".to_string(), Some("EOP_R2".to_string())),
                ("Shoulder".to_string(), Some("EOP_R3".to_string())),
            ]
        );
        assert!(e.problem.is_none(), "{:?}", e.problem);
    }

    #[test]
    fn a_reorder_or_reattach_that_renames_points_keeps_pieces_attached() {
        // Two lanes on the centreline (3.5 m and 5 m), a shoulder on the 5 m one.
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Lane", None, Some(5.0)), right("Shoulder", Some("EOP_R2"), None)], ..starter::sample() };
        let edge = |f: &AssemblyFile| {
            let p = f.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
            let lane = f.pieces.iter().find(|p| p.subassembly == "Shoulder").unwrap().attach.clone().unwrap();
            p.get(&lane).unwrap().0
        };
        assert!((edge(&f) - 5.0).abs() < 1e-9);
        let g = f.reorder(1, 0, &lib(), &codes()).unwrap();
        assert_eq!(g.pieces[2].attach.as_deref(), Some("EOP_R"), "the 5 m lane is first now");
        assert!((edge(&g) - 5.0).abs() < 1e-9, "still on the 5 m lane");
        // Lane, Curb on it, Lane (EOP_R2) on the centreline with a shoulder:
        // the lane and its shoulder re-attached to the curb's back move
        // nowhere, but a curb re-attached to the second lane moves after it.
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Curb", Some("EOP_R"), None), right("Lane", None, Some(5.0)), right("Shoulder", Some("EOP_R2"), None)], ..starter::sample() };
        let g = f.reattach(1, "EOP_R2", &lib(), &codes()).unwrap();
        assert_eq!(attaches(&g)[2], ("Curb".to_string(), Some("EOP_R2".to_string())));
        assert!((edge(&g) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn a_remove_that_renames_later_points_keeps_pieces_attached() {
        // Two lanes on the centreline (3.5 m and 5 m), a shoulder on the 5 m one (EOP_R2).
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Lane", None, Some(5.0)), right("Shoulder", Some("EOP_R2"), None)], ..starter::sample() };
        let (g, moved) = f.remove(0, &lib(), &codes()).unwrap();
        assert!(moved.is_empty());
        assert_eq!(g.pieces[1].attach.as_deref(), Some("EOP_R"), "the 5 m lane places EOP_R now");
        let p = g.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert!((p.get("EOP_R").unwrap().0 - 5.0).abs() < 1e-9);
        // Lane, Curb on it, Shoulder on the curb: removing the curb closes up.
        let f = AssemblyFile { pieces: vec![right("Lane", None, None), right("Curb", Some("EOP_R"), None), right("Shoulder", Some("CurbBackBottom_R"), None)], ..starter::sample() };
        let (g, moved) = f.remove(1, &lib(), &codes()).unwrap();
        assert_eq!(moved, [1]);
        assert_eq!(g.pieces[1].attach.as_deref(), Some("EOP_R"));
        assert!(f.remove(9, &lib(), &codes()).is_err());
    }

    #[test]
    fn mirror_side_copies_one_side_and_replaces_the_other() {
        // Right only: lane and curb on the right, a shoulder on the left.
        let f = AssemblyFile {
            pieces: vec![
                Piece { subassembly: "Lane".into(), side: Some(Side::Right), attach: None, values: vec![Parameter::new("Width", ParameterValue::Number(4.0))], mirror: false },
                Piece { subassembly: "Curb".into(), side: Some(Side::Right), attach: Some("EOP_R".into()), values: vec![], mirror: false },
                Piece { subassembly: "Lane".into(), side: Some(Side::Left), attach: None, values: vec![], mirror: false },
                Piece { subassembly: "Shoulder".into(), side: Some(Side::Left), attach: Some("EOP_L".into()), values: vec![], mirror: false },
            ],
            ..starter::sample()
        };
        let g = f.mirror_side(Side::Right, &lib(), &codes()).unwrap();
        assert_eq!(g.pieces.len(), 2);
        assert!(g.pieces.iter().all(|p| p.mirror));
        let p = g.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        let (l, r) = (p.get("EOP_L").unwrap(), p.get("EOP_R").unwrap());
        assert!((l.0 + r.0).abs() < 1e-9 && (r.0 - 4.0).abs() < 1e-9, "the left copies the right's 4 m: {l:?} {r:?}");
        assert!(p.get("CurbBackBottom_L").is_some());
        // Basic Road mirrored left onto right: every piece is a right piece
        // mirrored; turned round, the left copies stay where they were.
        let b = starter::basic_road();
        let before = b.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        let t = b.mirror_side(Side::Left, &lib(), &codes()).unwrap();
        assert!(t.pieces.iter().all(|p| p.side == Some(Side::Left) && p.mirror));
        let after = t.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert_eq!(before.get("ShoulderEdge_L"), after.get("ShoulderEdge_L"));
        assert_eq!(before.get("ShoulderEdge_R"), after.get("ShoulderEdge_R"));
    }

    #[test]
    fn piece_geometry_gives_each_piece_and_copy() {
        let f = starter::sample();
        let g = f.piece_geometry(&lib(), &codes()).unwrap();
        assert_eq!(g.iter().map(|p| (p.piece, p.mirrored)).collect::<Vec<_>>(), [(0, false), (0, true), (1, false), (1, true)]);
        let lane = &g[0];
        assert_eq!(lane.side, Side::Right);
        assert!(lane.points.iter().any(|(n, x, _)| n == "EOP_R" && *x > 0.0));
        assert!(!lane.links.is_empty());
        assert_eq!(lane.shapes.len(), 1, "the lane's pavement");
        assert!(g[1].points.iter().all(|(_, x, _)| *x <= 0.0), "the mirrored copy is on the left");
        assert_eq!(g[2].shapes.len(), 1, "the curb");
    }

    fn handles_of(f: &AssemblyFile, i: usize) -> Vec<(String, HandleKind, String)> {
        f.handles(i, &lib(), &codes()).unwrap().into_iter().map(|h| (h.param, h.kind, h.point)).collect()
    }

    #[test]
    fn handles_are_classed_by_how_the_piece_moves() {
        let f = starter::basic_road();
        assert_eq!(handles_of(&f, 0), [("Width".to_string(), HandleKind::Width, "EOP_R".to_string())]);
        assert_eq!(
            handles_of(&f, 1),
            [("Width".to_string(), HandleKind::Width, "ShoulderEdge_R".to_string()), ("Slope".to_string(), HandleKind::Slope, "ShoulderEdge_R".to_string())]
        );
        assert!(handles_of(&f, 2).is_empty(), "a daylight placed with no ground moves nothing");
        let s = starter::sample();
        let curb = handles_of(&s, 1);
        assert!(curb.iter().any(|(n, k, _)| n == "Height" && *k == HandleKind::Depth), "the curb's height raises its top: {curb:?}");
        assert!(curb.iter().any(|(n, k, _)| n == "TopWidth" && *k == HandleKind::Width), "{curb:?}");
        // A unit marks a slope whatever the geometry says.
        let mut subs = lib();
        let sh = subs.iter_mut().find(|s| s.name == "Shoulder").unwrap();
        sh.parameters.iter_mut().find(|p| p.name == "Width").unwrap().unit = NumberUnit::Angle;
        let kinds: Vec<_> = f.handles(1, &subs, &codes()).unwrap().into_iter().map(|h| h.kind).collect();
        assert_eq!(kinds, [HandleKind::Slope, HandleKind::Slope]);
    }

    #[test]
    fn a_drag_gives_a_snapped_value() {
        let f = starter::basic_road();
        let h = f.handles(0, &lib(), &codes()).unwrap().remove(0);
        assert_eq!(h.value, 3.5);
        assert!((h.at.0 - 3.5).abs() < 1e-9);
        // The lane's width: 0.16 m outwards is 3.65 at 0.05 m steps, 3.66 fine.
        assert_eq!(h.dragged((0.16, 0.0), false), 3.65);
        assert_eq!(h.dragged((0.16, 0.0), true), 3.66);
        assert_eq!(h.dragged((0.0, 0.3), false), 3.5, "straight up does not widen it");
        let slope = f.handles(1, &lib(), &codes()).unwrap().into_iter().find(|h| h.kind == HandleKind::Slope).unwrap();
        assert_eq!(slope.value, -4.0);
        // 1.5 m out: 0.03 m up is +2 %.
        assert_eq!(slope.dragged((0.0, 0.03), false), -2.0);
        assert_eq!(slope.dragged((0.0, 0.0301), true), -1.99);
        let wider = f.with_piece_value(0, "Width", 3.65);
        let p = wider.resolve_with(&lib(), &codes()).unwrap().place(None).unwrap();
        assert!((p.get("EOP_R").unwrap().0 - 3.65).abs() < 1e-9 && (p.get("EOP_L").unwrap().0 + 3.65).abs() < 1e-9, "both sides follow");
    }

}
