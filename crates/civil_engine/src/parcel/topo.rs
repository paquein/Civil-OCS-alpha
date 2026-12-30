// SPDX-License-Identifier: GPL-3.0-or-later
//! Segment topology (Civil 3D builds parcels from a site's segments):
//! segments are split where they meet (crossings and T-junctions), ends
//! within [`SNAP`] are one node and repeated segments are one, so two
//! parcels that share an edge share one segment. Faces are the closed
//! regions the segments enclose: from each node the edges are sorted by
//! direction, and walking every edge with the face on its left (at each
//! node taking the edge just clockwise of the one we came in on) traces
//! the counter-clockwise boundary of each bounded face; the
//! clockwise outer boundaries are dropped. Dangling edges are left out of
//! the faces.
//!
//! Limit: a group of segments standing alone inside a face (an island) is
//! not cut out of it.

use super::geom::*;

/// The segments split at every meeting, repeats and zero-length pieces
/// removed.
pub fn normalize(segs: &[Seg]) -> Vec<Seg> {
    let segs: Vec<Seg> = segs.iter().copied().filter(|s| s.length() > SNAP).collect();
    let mut cuts: Vec<Vec<f64>> = vec![Vec::new(); segs.len()];
    for i in 0..segs.len() {
        for j in i + 1..segs.len() {
            for (ti, tj) in intersect(&segs[i], &segs[j]) {
                cuts[i].push(ti);
                cuts[j].push(tj);
            }
        }
    }
    let mut out: Vec<Seg> = Vec::new();
    for (s, mut ts) in segs.iter().zip(cuts) {
        let len = s.length();
        ts.retain(|t| *t * len > SNAP && (1.0 - *t) * len > SNAP);
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b) * len <= SNAP);
        let mut all = vec![0.0];
        all.extend(ts);
        all.push(1.0);
        for w in all.windows(2) {
            let mut p = s.part(w[0], w[1]);
            // Ends exactly where the cut points are, so nodes match.
            if w[0] == 0.0 {
                p.a = s.a;
            }
            if w[1] == 1.0 {
                p.b = s.b;
            }
            if p.length() > SNAP {
                out.push(p);
            }
        }
    }
    // Snap ends to shared nodes, then drop repeats (either direction).
    let mut nodes: Vec<P2> = Vec::new();
    let mut node = |q: P2| -> P2 {
        match nodes.iter().find(|n| same(**n, q)) {
            Some(n) => *n,
            None => {
                nodes.push(q);
                q
            }
        }
    };
    let mut kept: Vec<Seg> = Vec::new();
    for mut s in out {
        s.a = node(s.a);
        s.b = node(s.b);
        if same(s.a, s.b) {
            continue;
        }
        let dup = kept.iter().any(|k| {
            (k.a == s.a && k.b == s.b && (k.bulge - s.bulge).abs() < 1e-6) || (k.a == s.b && k.b == s.a && (k.bulge + s.bulge).abs() < 1e-6) || (!k.is_arc() && !s.is_arc() && ((k.a == s.a && k.b == s.b) || (k.a == s.b && k.b == s.a)))
        });
        if !dup {
            kept.push(s);
        }
    }
    kept
}

/// The nodes of normalized segments and, per segment, its two node indices.
fn graph(segs: &[Seg]) -> (Vec<P2>, Vec<(usize, usize)>) {
    let mut nodes: Vec<P2> = Vec::new();
    let mut idx = |q: P2| -> usize {
        match nodes.iter().position(|n| same(*n, q)) {
            Some(i) => i,
            None => {
                nodes.push(q);
                nodes.len() - 1
            }
        }
    };
    let ends = segs.iter().map(|s| (idx(s.a), idx(s.b))).collect();
    (nodes, ends)
}

/// Which segments (indices into normalized `segs`) bound a face: those left
/// after dangling ones are removed again and again.
pub fn face_edges(segs: &[Seg]) -> Vec<bool> {
    let (nodes, ends) = graph(segs);
    let mut alive = vec![true; segs.len()];
    loop {
        let mut degree = vec![0usize; nodes.len()];
        for (k, (a, b)) in ends.iter().enumerate() {
            if alive[k] {
                degree[*a] += 1;
                degree[*b] += 1;
            }
        }
        let mut changed = false;
        for (k, (a, b)) in ends.iter().enumerate() {
            if alive[k] && (degree[*a] < 2 || degree[*b] < 2) && a != b {
                alive[k] = false;
                changed = true;
            }
        }
        if !changed {
            return alive;
        }
    }
}

/// The bounded faces of normalized segments, each a counter-clockwise ring.
pub fn faces(segs: &[Seg]) -> Vec<Vec<Seg>> {
    let alive = face_edges(segs);
    let live: Vec<Seg> = segs.iter().zip(&alive).filter(|(_, a)| **a).map(|(s, _)| *s).collect();
    let (nodes, ends) = graph(&live);
    // Half-edges: 2k runs a→b, 2k+1 runs b→a.
    let half = |h: usize| -> Seg { if h % 2 == 0 { live[h / 2] } else { live[h / 2].reversed() } };
    let from = |h: usize| -> usize { if h % 2 == 0 { ends[h / 2].0 } else { ends[h / 2].1 } };
    let to = |h: usize| -> usize { if h % 2 == 0 { ends[h / 2].1 } else { ends[h / 2].0 } };
    let mut out_of: Vec<Vec<(f64, usize)>> = vec![Vec::new(); nodes.len()];
    for h in 0..2 * live.len() {
        out_of[from(h)].push((half(h).leaving_angle(), h));
    }
    for v in &mut out_of {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let next = |h: usize| -> usize {
        let v = to(h);
        let twin = h ^ 1;
        let list = &out_of[v];
        let i = list.iter().position(|(_, x)| *x == twin).expect("twin leaves v");
        list[(i + list.len() - 1) % list.len()].1
    };
    let mut used = vec![false; 2 * live.len()];
    let mut out = Vec::new();
    for start in 0..2 * live.len() {
        if used[start] {
            continue;
        }
        let mut ring = Vec::new();
        let mut h = start;
        let mut guard = 0;
        while !used[h] && guard <= 2 * live.len() {
            used[h] = true;
            ring.push(half(h));
            h = next(h);
            guard += 1;
        }
        if h == start && ring_area(&ring) > 1e-6 {
            out.push(ring);
        }
    }
    out
}
