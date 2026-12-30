// SPDX-License-Identifier: GPL-3.0-or-later
//! Region colours (SPEC F1, A13): a fixed palette of eight, given by
//! assembly, so two regions with the same assembly look the same and
//! neighbours with different ones do not. The drawing (boundary lines,
//! labels, the selected region's outline), the composer's regions table
//! and Civil Properties all ask here, so a region is one colour everywhere.
//!
//! Every colour reads on OCS's dark model background and on a white one
//! (contrast at least 3:1 on both; a test checks it).

use crate::corridor::Region;

/// The palette, as red, green, blue.
pub const PALETTE: [[u8; 3]; 8] = [
    [46, 134, 222],  // blue
    [214, 112, 20],  // orange
    [34, 153, 84],   // green
    [204, 82, 190],  // magenta
    [0, 150, 160],   // teal
    [226, 80, 72],   // red
    [134, 110, 236], // violet
    [148, 134, 16],  // olive
];

/// The palette's names, for a tooltip or a list.
pub const NAMES: [&str; 8] = ["blue", "orange", "green", "magenta", "teal", "red", "violet", "olive"];

/// OCS's dark model background.
pub const DARK_BACKGROUND: [u8; 3] = [0x23, 0x23, 0x23];
/// A light model background (white, and paper).
pub const LIGHT_BACKGROUND: [u8; 3] = [255, 255, 255];

/// Where an assembly's name wants to sit in the palette: the same name asks
/// for the same colour in every corridor.
fn wanted(assembly: &str) -> usize {
    // FNV-1a over the name without case or outer blanks.
    let mut h: u32 = 0x811c_9dc5;
    for b in assembly.trim().to_lowercase().bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    (h % PALETTE.len() as u32) as usize
}

/// The palette index of each assembly in `assemblies` (one per region, in
/// region order). The same assembly always gets the same index; a different
/// one takes the next free colour when its own is taken, so up to eight
/// assemblies in a corridor are all told apart. Past eight they share.
pub fn indices<S: AsRef<str>>(assemblies: &[S]) -> Vec<usize> {
    let n = PALETTE.len();
    let mut given: Vec<(String, usize)> = Vec::new();
    assemblies
        .iter()
        .map(|a| {
            let key = a.as_ref().trim().to_lowercase();
            if let Some((_, i)) = given.iter().find(|(k, _)| *k == key) {
                return *i;
            }
            let first = wanted(&key);
            let i = (0..n).map(|step| (first + step) % n).find(|i| !given.iter().any(|(_, g)| g == i)).unwrap_or(first);
            given.push((key, i));
            i
        })
        .collect()
}

/// The colour of each region of a corridor. A corridor with no regions is
/// one region of `assembly`.
pub fn of_regions(regions: &[Region], assembly: &str) -> Vec<[u8; 3]> {
    if regions.is_empty() {
        return vec![PALETTE[indices(&[assembly])[0]]];
    }
    let names: Vec<&str> = regions.iter().map(|r| r.assembly.as_str()).collect();
    indices(&names).into_iter().map(|i| PALETTE[i]).collect()
}

/// WCAG relative luminance of a colour.
pub fn luminance([r, g, b]: [u8; 3]) -> f64 {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG contrast ratio of two colours (1 to 21).
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_reads_on_dark_and_light() {
        for (c, name) in PALETTE.iter().zip(NAMES) {
            for bg in [DARK_BACKGROUND, LIGHT_BACKGROUND, [0, 0, 0]] {
                let k = contrast(*c, bg);
                assert!(k >= 3.0, "{name} on {bg:?}: {k:.2}");
            }
        }
        // And no two are the same.
        for i in 0..PALETTE.len() {
            for j in i + 1..PALETTE.len() {
                assert_ne!(PALETTE[i], PALETTE[j]);
            }
        }
    }

    #[test]
    fn same_assembly_same_colour_and_different_ones_differ() {
        let i = indices(&["Basic Road", "Wide", "basic road ", "Bridge", "Wide"]);
        assert_eq!(i[0], i[2], "case and blanks do not matter");
        assert_eq!(i[1], i[4]);
        assert!(i[0] != i[1] && i[1] != i[3] && i[0] != i[3]);
        // The name alone decides when nothing is in the way: the same in
        // another corridor.
        assert_eq!(indices(&["Basic Road"])[0], i[0]);
        // Eight different assemblies take all eight colours; a ninth shares.
        let names: Vec<String> = (0..9).map(|k| format!("Assembly {k}")).collect();
        let mut eight = indices(&names)[..8].to_vec();
        eight.sort_unstable();
        assert_eq!(eight, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn a_corridor_without_regions_is_one_colour() {
        assert_eq!(of_regions(&[], "Basic Road"), vec![PALETTE[indices(&["Basic Road"])[0]]]);
    }
}
