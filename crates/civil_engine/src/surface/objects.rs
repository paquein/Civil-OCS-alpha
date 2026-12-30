// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs. Road has no drawing-object
// input, so this follows Civil 3D's Add Drawing Objects.

use super::*;

/// The kind of drawing objects added to a surface (Civil 3D's Add Drawing
/// Objects).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    /// Point entities, at their z.
    Points,
    /// Block references, at their insertion point's z.
    Blocks,
    /// Text and multiline text, at the elevation the text reads.
    Text,
    /// 3D faces: their corners, and their edges when kept.
    Faces,
    /// Polyface and polygon meshes: their vertices, and their edges when
    /// kept.
    Meshes,
    /// A DEM file (ESRI ASCII grid): its cell centers (RD_SURFDEM).
    Dem,
}

impl std::fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Points => "points",
            Self::Blocks => "blocks",
            Self::Text => "text",
            Self::Faces => "faces",
            Self::Meshes => "meshes",
            Self::Dem => "DEM",
        })
    }
}

/// One set of drawing objects added to a surface, kept as plain
/// (northing, easting, elevation) so a rebuild needs no drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingObjects {
    pub kind: ObjectKind,
    pub points: Vec<[f64; 3]>,
    /// Faces and meshes with their edges kept (Civil 3D's "Maintain edges
    /// from objects"): pairs of indices into `points`, built as TIN
    /// constraints like breaklines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<[u32; 2]>,
    /// Where the set came from, when it isn't the drawing (a DEM's file
    /// name and step), for LIST.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl DrawingObjects {
    /// Faces (each a closed ring of 3D corners, [northing, easting, z]) as
    /// surface data: every corner once (the first one at a plan position
    /// is kept, as the TIN does), and with `keep_edges` every side once,
    /// visible or not. A side from a corner to itself (a triangle's
    /// repeated fourth corner) is no side.
    pub fn from_faces(kind: ObjectKind, faces: &[Vec<[f64; 3]>], keep_edges: bool) -> Self {
        let mut points: Vec<[f64; 3]> = Vec::new();
        let mut index: std::collections::HashMap<(u64, u64), u32> = std::collections::HashMap::new();
        let mut edges: Vec<[u32; 2]> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for face in faces {
            let ids: Vec<u32> = face
                .iter()
                .map(|c| {
                    // +0.0 so -0.0 and 0.0 are one place.
                    let key = ((c[0] + 0.0).to_bits(), (c[1] + 0.0).to_bits());
                    *index.entry(key).or_insert_with(|| {
                        points.push(*c);
                        points.len() as u32 - 1
                    })
                })
                .collect();
            if !keep_edges || ids.len() < 2 {
                continue;
            }
            for k in 0..ids.len() {
                let (a, b) = (ids[k], ids[(k + 1) % ids.len()]);
                if a != b && seen.insert((a.min(b), a.max(b))) {
                    edges.push([a, b]);
                }
            }
        }
        Self { kind, points, edges, source: None }
    }
}

/// The elevation a text reads, or `None` if it isn't a number. Multiline
/// text formatting (`\f…;`, `\H…;`, `\C…;`, `{ }`, `\P` and the like) is
/// removed first; the rest, trimmed, must be one finite number.
pub fn text_elevation(value: &str) -> Option<f64> {
    let mut out = String::new();
    let mut it = value.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' | '}' => {}
            '\\' => match it.next() {
                // Codes with an argument up to ';'.
                Some('f' | 'F' | 'H' | 'h' | 'C' | 'c' | 'T' | 't' | 'Q' | 'q' | 'W' | 'w' | 'A' | 'a' | 'p') => {
                    for d in it.by_ref() {
                        if d == ';' {
                            break;
                        }
                    }
                }
                Some('P' | '~') => out.push(' '),
                Some(d @ ('\\' | '{' | '}')) => out.push(d),
                // \S stacks (fractions) and anything else: not an elevation.
                Some('S') => return None,
                _ => {}
            },
            _ => out.push(c),
        }
    }
    let s = out.trim();
    if s.is_empty() {
        return None;
    }
    s.parse::<f64>().ok().filter(|z| z.is_finite())
}
