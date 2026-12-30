// SPDX-License-Identifier: LGPL-2.1-or-later
//! What depends on an alignment, a profile, a surface or a corridor in a
//! project folder: for an alignment, the offsets that follow it, its
//! profiles, the profile views and section views of it, its sample line
//! groups, the corridors that use it, and its superelevation; for a profile,
//! the corridors that use it, the profile views that show or mark it, the
//! superimposed profiles built from it, and the offset profiles that follow
//! it; for a surface, the corridors and gradings that use it, the volume
//! surfaces built from it, the surface profiles sampled from it, the
//! polyline sections sampled on it, its own grading, and the section views
//! that draw it; for a corridor, the corridor surfaces built from it and the
//! section views of its alignment.
//!
//! Read in one place so the plugin's delete, split and join refusals and the
//! editor window's Delete confirmation name the same things, and in the same
//! order. Reading only; nothing is written.

use serde::Deserialize;

use crate::corridor::CorridorData;
use crate::project::Project;
use crate::section::SampleLines;
use crate::superelevation::SuperFile;

/// The things that use an alignment, by their stored names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlignmentDependents {
    /// Offset alignments that follow it.
    pub offsets: Vec<String>,
    /// Its profiles.
    pub profiles: Vec<String>,
    /// Profile views of it.
    pub profile_views: Vec<String>,
    /// Sample line groups of it.
    pub sample_lines: Vec<String>,
    /// Section view layouts of it, by the group they draw.
    pub section_views: Vec<String>,
    /// Corridors that use it: as theirs, or as a target.
    pub corridors: Vec<String>,
    /// Whether it has superelevation settings.
    pub superelevation: bool,
    /// Whether it has rail cant settings.
    pub rail_cant: bool,
}

impl AlignmentDependents {
    /// Whether nothing else in the project uses the alignment.
    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
            && self.profiles.is_empty()
            && self.profile_views.is_empty()
            && self.sample_lines.is_empty()
            && self.section_views.is_empty()
            && self.corridors.is_empty()
            && !self.superelevation
            && !self.rail_cant
    }

    /// One line per thing, ordered as the commands have always named them:
    /// offsets, profiles, profile views, sample lines, section views,
    /// corridors, the superelevation, then the rail cant.
    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.offsets.iter().map(|n| format!("offset '{n}' (follows it)")));
        out.extend(self.profiles.iter().map(|n| format!("profile '{n}'")));
        out.extend(self.profile_views.iter().map(|n| format!("profile view '{n}'")));
        out.extend(self.sample_lines.iter().map(|n| format!("sample lines '{n}'")));
        out.extend(self.section_views.iter().map(|n| format!("section views of '{n}'")));
        out.extend(self.corridors.iter().map(|n| format!("corridor '{n}'")));
        if self.superelevation {
            out.push("its superelevation".into());
        }
        if self.rail_cant {
            out.push("its rail cant".into());
        }
        out
    }
}

/// The things that use a surface, by their stored names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SurfaceDependents {
    /// Corridors whose surface rules target it. A corridor that rebuilds
    /// without it fails, so a delete is refused.
    pub corridors: Vec<String>,
    /// Gradings graded to it. Refused: grading again would fail.
    pub gradings: Vec<String>,
    /// Volume surfaces built from it (`GridVolume` or `TinVolume`, as base
    /// or comparison).
    /// Refused: a rebuild samples the sources again.
    pub volumes: Vec<String>,
    /// Surface profiles sampled from it, as `name (alignment)`. Refused: a
    /// later surface change could no longer refresh them.
    pub profiles: Vec<String>,
    /// Polyline sections sampled on it (`RD_POLYSECTION`,
    /// `polysections.json`), by the path's handle. Refused: `REDRAW` would
    /// have no surface to sample them on.
    pub polyline_sections: Vec<String>,
    /// The grading whose own surface this is (`Definition::Grading`).
    /// Refused: `RD_PAD DEL` deletes the grading and its surface together.
    pub grading: Option<String>,
    /// Section view layouts that draw it, as `alignment/group` (they draw
    /// every surface). Their drawn lines stay until they are redrawn.
    pub sections: Vec<String>,
    /// Pipe and water networks that read their rims and cover from it (the
    /// network's surface, or a water network's finished surface). Refused:
    /// a compute or an edit of the network would fail with `No surface`
    /// (hunt 3: Delete Surface took it and Compute Pipe Network refused).
    pub networks: Vec<String>,
    /// River models whose cross sections are cut on it. Refused: the model
    /// could not be computed again.
    pub rivers: Vec<String>,
}

impl SurfaceDependents {
    /// The things the project rebuilds from the surface, which a delete
    /// would break, as the refusal names them.
    pub fn blockers(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.corridors.iter().map(|n| format!("corridor '{n}' (targets it)")));
        out.extend(self.gradings.iter().map(|n| format!("grading '{n}' (graded to it)")));
        out.extend(self.volumes.iter().map(|n| format!("volume surface '{n}' (built from it)")));
        out.extend(self.profiles.iter().map(|n| format!("surface profile '{n}'")));
        out.extend(self.polyline_sections.iter().map(|n| format!("polyline section '{n}' (samples it)")));
        if let Some(g) = &self.grading {
            out.push(format!("grading '{g}' (its own surface; RD_PAD DEL={g} deletes both)"));
        }
        out.extend(self.networks.iter().map(|n| format!("pipe network '{n}' (its rims and cover are read from it)")));
        out.extend(self.rivers.iter().map(|n| format!("river model '{n}' (its cross sections are cut on it)")));
        out
    }

    /// The drawing views that keep what they have until they are redrawn
    /// (every section view draws every surface).
    pub fn affected(&self) -> Vec<String> {
        self.sections.iter().map(|n| format!("section view '{n}'")).collect()
    }

    /// Whether the surface is used by nothing at all.
    pub fn is_empty(&self) -> bool {
        self.blockers().is_empty() && self.affected().is_empty()
    }

    /// Whether a delete is refused: something in the project rebuilds from
    /// the surface and would fail without it.
    pub fn is_blocked(&self) -> bool {
        !self.blockers().is_empty()
    }
}

/// The things that use a corridor, by their stored names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorridorDependents {
    /// Surfaces built from it (Civil 3D corridor surfaces). Refused: they
    /// rebuild with the corridor.
    pub surfaces: Vec<String>,
    /// Section view layouts of its alignment, as `alignment/group`: they
    /// draw its top. Their drawn lines stay until they are redrawn.
    pub sections: Vec<String>,
}

impl CorridorDependents {
    /// The things a delete would break, as the refusal names them.
    pub fn blockers(&self) -> Vec<String> {
        self.surfaces.iter().map(|n| format!("corridor surface '{n}' (built from it)")).collect()
    }

    /// The section views that draw the corridor's top until they are
    /// redrawn.
    pub fn affected(&self) -> Vec<String> {
        self.sections.iter().map(|n| format!("section view '{n}'")).collect()
    }

    /// Whether the corridor is used by nothing at all.
    pub fn is_empty(&self) -> bool {
        self.blockers().is_empty() && self.affected().is_empty()
    }

    /// Whether a delete is refused: something in the project rebuilds from
    /// the corridor and would fail without it.
    pub fn is_blocked(&self) -> bool {
        !self.blockers().is_empty()
    }
}

/// A grading's JSON fields the dependents need; the rest of the record (its
/// footprint and criteria) is the plugin's.
#[derive(Deserialize)]
struct GradingRef {
    name: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    surface: String,
}

/// A feature-line grading without a ground has no `surface`; never null.
fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// A profile view's JSON fields the dependents need; the rest of the record
/// (the grid, bands and projected objects) is the plugin's.
#[derive(Deserialize)]
struct ProfileViewRef {
    name: String,
    alignment: String,
    /// The alignments crossing this view's, and the profile of each marked
    /// there (`RD_PROFILEPROJECT PROFILE=`).
    #[serde(default)]
    crossings: Vec<CrossingRef>,
}

/// An alignment crossing a view's, and the profile marked there.
#[derive(Deserialize)]
struct CrossingRef {
    alignment: String,
    #[serde(default)]
    profile: Option<String>,
}

/// The things that use a profile, by their stored names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileDependents {
    /// Corridors that use it: as their design profile, or as an elevation
    /// target. A delete is refused while one does.
    pub corridors: Vec<String>,
    /// Profile views that show it: the views of its own alignment, and views
    /// of other alignments that mark it where they cross. A view's own
    /// alignment is shown in brackets when it is not the profile's.
    pub views: Vec<String>,
    /// The alignments of `views`, for a redraw after the delete.
    pub view_alignments: Vec<String>,
    /// Superimposed profiles built from it, as `name (alignment)`.
    pub superimposed: Vec<String>,
    /// Offset profiles that follow it.
    pub offsets: Vec<String>,
}

impl ProfileDependents {
    /// Whether nothing else in the project uses the profile.
    pub fn is_empty(&self) -> bool {
        self.corridors.is_empty() && self.views.is_empty() && self.superimposed.is_empty() && self.offsets.is_empty()
    }

    /// One line per thing, in the order the delete confirmation names them:
    /// corridors, profile views, superimposed profiles, then offsets.
    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.corridors.iter().map(|n| format!("corridor '{n}'")));
        out.extend(self.views.iter().map(|n| format!("profile view '{n}'")));
        out.extend(self.superimposed.iter().map(|n| format!("superimposed profile '{n}'")));
        out.extend(self.offsets.iter().map(|n| format!("offset profile '{n}' (follows it)")));
        out
    }
}

/// A section view layout's JSON fields the dependents need.
#[derive(Deserialize)]
struct SectionViewRef {
    alignment: String,
    group: String,
}

/// A polyline section's JSON fields the dependents need; the rest of the
/// record (its path, view and grids) is the plugin's.
#[derive(Deserialize)]
struct PolylineSectionRef {
    handle: String,
    surface: String,
}

impl Project {
    /// What uses alignment `name`, read from the project folder. Names are
    /// matched ignoring case, as the references the project stores are.
    pub fn alignment_dependents(&self, name: &str) -> AlignmentDependents {
        let is = |n: &str| n.eq_ignore_ascii_case(name);
        let offsets = self
            .alignments()
            .into_iter()
            .filter(|a| a.offset_of.as_ref().is_some_and(|l| is(&l.parent)))
            .map(|a| a.name.unwrap_or_default())
            .collect();
        let profiles = self.profiles(name).into_iter().map(|p| p.name).collect();
        let profile_views = read_json::<Vec<ProfileViewRef>>(&self.dir.join("profileviews.json"))
            .unwrap_or_default()
            .into_iter()
            .filter(|v| is(&v.alignment))
            .map(|v| v.name)
            .collect();
        let sample_lines = read_records::<SampleLines>(&self.dir.join("samplelines").join(crate::names::file_stem(name)))
            .into_iter()
            .filter(|g| is(&g.alignment))
            .map(|g| g.name)
            .collect();
        let section_views = read_json::<Vec<SectionViewRef>>(&self.dir.join("sectionviews.json"))
            .unwrap_or_default()
            .into_iter()
            .filter(|v| is(&v.alignment))
            .map(|v| v.group)
            .collect();
        let mut corridors: Vec<String> = read_records::<CorridorData>(&self.dir.join("corridor"))
            .into_iter()
            .filter(|c| uses_alignment(c, name))
            .map(|c| c.name)
            .collect();
        corridors.sort_by_key(|n| n.to_lowercase());
        let superelevation = read_json::<SuperFile>(&self.super_path(name)).is_some();
        let rail_cant = self.rail_path(name).is_file();
        AlignmentDependents {
            offsets,
            profiles,
            profile_views,
            sample_lines,
            section_views,
            corridors,
            superelevation,
            rail_cant,
        }
    }

    /// What uses surface `name`, read from the project folder. Names are
    /// matched ignoring case, as the references the project stores are.
    pub fn surface_dependents(&self, name: &str) -> SurfaceDependents {
        let is = |n: &str| n.eq_ignore_ascii_case(name);
        let surfaces = self.surfaces();
        // A surface the project doesn't have uses nothing and is used by
        // nothing.
        let Some(surface) = surfaces.iter().find(|s| is(&s.name)) else { return SurfaceDependents::default() };
        let mut corridors: Vec<String> = read_records::<CorridorData>(&self.dir.join("corridor"))
            .into_iter()
            .filter(|c| c.surface.as_ref().is_some_and(|s| is(s)) || c.slot_maps().any(|m| m.names_surface(name)))
            .map(|c| c.name)
            .collect();
        corridors.sort_by_key(|n| n.to_lowercase());
        // Pads (`grading/`) and feature-line gradings (`featgradings/`).
        let mut gradings: Vec<String> = read_records::<GradingRef>(&self.dir.join("grading"))
            .into_iter()
            .chain(read_records::<GradingRef>(&self.dir.join("featgradings")))
            .filter(|g| is(&g.surface))
            .map(|g| g.name)
            .collect();
        gradings.sort_by_key(|n| n.to_lowercase());
        let volumes: Vec<String> = surfaces
            .iter()
            .filter(|v| v.definition.volume_sources().is_some_and(|(base, comparison)| is(base) || is(comparison)))
            .map(|v| v.name.clone())
            .collect();
        let mut profiles = Vec::new();
        for ad in self.alignments() {
            let Some(a) = ad.name else { continue };
            for pr in self.profiles(&a) {
                if matches!(&pr.source, crate::profile::Source::Surface { surface, .. } if is(surface)) {
                    profiles.push(format!("{} ({})", pr.name, pr.alignment));
                }
            }
        }
        let polyline_sections: Vec<String> = read_json::<Vec<PolylineSectionRef>>(&self.dir.join("polysections.json"))
            .unwrap_or_default()
            .into_iter()
            .filter(|s| is(&s.surface))
            .map(|s| s.handle)
            .collect();
        let grading = match &surface.definition {
            crate::surface::Definition::Grading { grading } => Some(grading.clone()),
            _ => None,
        };
        // Every section view draws every surface.
        let sections = read_json::<Vec<SectionViewRef>>(&self.dir.join("sectionviews.json"))
            .unwrap_or_default()
            .into_iter()
            .map(|v| format!("{}/{}", v.alignment, v.group))
            .collect();
        // A network or a river file that does not read is left out: its
        // own commands report it.
        use crate::hydraulics::{pipenet, river};
        let networks = pipenet::network_names(&self.dir)
            .into_iter()
            .filter(|n| pipenet::load_network(&self.dir, n).is_ok_and(|(_, net)| is(&net.surface) || net.water.as_ref().is_some_and(|w| is(w.finished.trim()))))
            .collect();
        let rivers = river::river_names(&self.dir).into_iter().filter(|n| river::load_river(&self.dir, n).is_ok_and(|(_, m)| is(&m.surface))).collect();
        SurfaceDependents { corridors, gradings, volumes, profiles, polyline_sections, grading, sections, networks, rivers }
    }

    /// What uses corridor `name`, read from the project folder. Names are
    /// matched ignoring case, as the references the project stores are.
    pub fn corridor_dependents(&self, name: &str) -> CorridorDependents {
        let is = |n: &str| n.eq_ignore_ascii_case(name);
        let corridors = self.corridors();
        // A corridor the project doesn't have uses nothing and is used by
        // nothing.
        let Some(corridor) = corridors.iter().find(|c| is(&c.name)) else { return CorridorDependents::default() };
        let mut surfaces: Vec<String> = self
            .surfaces()
            .into_iter()
            .filter(|s| matches!(&s.definition, crate::surface::Definition::Corridor { corridor, .. } if is(corridor)))
            .map(|s| s.name)
            .collect();
        surfaces.sort_by_key(|n| n.to_lowercase());
        // Section views of the corridor's alignment draw every corridor on it.
        let sections = read_json::<Vec<SectionViewRef>>(&self.dir.join("sectionviews.json"))
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v.alignment.eq_ignore_ascii_case(&corridor.alignment))
            .map(|v| format!("{}/{}", v.alignment, v.group))
            .collect();
        CorridorDependents { surfaces, sections }
    }

    /// What uses profile `name` of `alignment`, read from the project folder.
    /// Names are matched ignoring case, as the references the project stores
    /// are.
    pub fn profile_dependents(&self, alignment: &str, name: &str) -> ProfileDependents {
        // A profile the project doesn't have uses nothing and is used by
        // nothing: its alignment's views would otherwise show it.
        if !self.profiles(alignment).iter().any(|q| q.name.eq_ignore_ascii_case(name)) {
            return ProfileDependents::default();
        }
        let is_a = |n: &str| n.eq_ignore_ascii_case(alignment);
        let is_p = |n: &str| n.eq_ignore_ascii_case(name);
        let mut corridors: Vec<String> = read_records::<CorridorData>(&self.dir.join("corridor"))
            .into_iter()
            .filter(|c| crate::save_review::uses_profile(c, alignment, name))
            .map(|c| c.name)
            .collect();
        corridors.sort_by_key(|n| n.to_lowercase());
        corridors.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        let mut views = Vec::new();
        let mut view_alignments: Vec<String> = Vec::new();
        for v in read_json::<Vec<ProfileViewRef>>(&self.dir.join("profileviews.json")).unwrap_or_default() {
            let own = is_a(&v.alignment);
            let crossed = v.crossings.iter().any(|c| is_a(&c.alignment) && c.profile.as_deref().is_some_and(is_p));
            if own || crossed {
                views.push(if own { v.name } else { format!("{} ({})", v.name, v.alignment) });
                if !view_alignments.iter().any(|a| a.eq_ignore_ascii_case(&v.alignment)) {
                    view_alignments.push(v.alignment);
                }
            }
        }

        let mut superimposed = Vec::new();
        let mut offsets = Vec::new();
        for ad in self.alignments() {
            let Some(a) = ad.name else { continue };
            for pr in self.profiles(&a) {
                if pr.superimposed_of.as_ref().is_some_and(|l| is_a(&l.alignment) && is_p(&l.profile)) {
                    superimposed.push(format!("{} ({})", pr.name, pr.alignment));
                }
                if is_a(&pr.alignment) && pr.offset_of.as_ref().is_some_and(|l| is_p(&l.parent)) {
                    offsets.push(pr.name);
                }
            }
        }
        ProfileDependents { corridors, views, view_alignments, superimposed, offsets }
    }
}

/// Whether a corridor uses `name`: as its own alignment, or as a width or
/// elevation target.
fn uses_alignment(c: &CorridorData, name: &str) -> bool {
    let is = |n: &str| n.eq_ignore_ascii_case(name);
    is(&c.alignment) || c.targets.iter().any(|t| is(&t.alignment)) || c.elevation_targets.iter().any(|t| is(&t.alignment)) || c.slot_maps().any(|m| m.names_alignment(name))
}

/// A JSON file, or `None` when it is missing or can't be read.
fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Named JSON records in `dir`; unreadable files and ones that don't
/// deserialize are left out.
fn read_records<T: serde::de::DeserializeOwned>(dir: &std::path::Path) -> Vec<T> {
    crate::names::sorted_paths(dir)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| read_json(&p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::alignment::build::{self, Pi};
    use crate::alignment::{AlignmentData, OffsetOf};
    use crate::profile::{Pvi, ProfileData, Source};
    use crate::section::SampleLines;
    use crate::Point;

    fn temp(tag: &str) -> Project {
        let root = crate::test_support::TempDir::new(&format!("dependents-{tag}"));
        Project::new("P", root.path())
    }

    fn line(name: &str) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn write(path: std::path::PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn sample_line_groups_are_listed_in_name_order_every_time() {
        let p = temp("sl-order");
        p.save_alignment(&line("Main")).unwrap();
        let mut want: Vec<String> = (0..30).map(|i| format!("G{:02}", (i * 11) % 30)).collect();
        for n in &want {
            let g = SampleLines::new(n, "Main");
            write(p.dir.join("samplelines").join("Main").join(format!("{n}.json")), &serde_json::to_string(&g).unwrap());
        }
        want.sort();
        assert_eq!(p.alignment_dependents("Main").sample_lines, want);
    }

    /// One of everything that can use an alignment, plus a decoy on another
    /// alignment that must not be named.
    #[test]
    fn every_dependent_is_found_and_the_decoys_are_not() {
        let p = temp("all");
        p.save_alignment(&line("Main")).unwrap();
        p.save_alignment(&line("Other")).unwrap();
        p.save_alignment(&AlignmentData {
            offset_of: Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() }),
            ..line("Off")
        })
        .unwrap();
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            desc: None,
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        })
        .unwrap();
        write(
            p.dir.join("profileviews.json"),
            r#"[{"name":"PV","alignment":"Main","origin":[0,0]},{"name":"PV2","alignment":"Other","origin":[0,0]}]"#,
        );
        let g = SampleLines::new("SL", "Main");
        write(p.dir.join("samplelines").join("Main").join("SL.json"), &serde_json::to_string(&g).unwrap());
        write(
            p.dir.join("sectionviews.json"),
            r#"[{"alignment":"Main","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1},{"alignment":"Other","group":"SL2","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1}]"#,
        );
        // C1 is Main's; C2 is Other's but targets Main.
        for (name, alignment) in [("C1", "Main"), ("C2", "Other")] {
            let c = CorridorData {
                name: name.into(),
                alignment: alignment.into(),
                profile: "FG".into(),
                assembly: "Road".into(),
                surface: None,
                start: None,
                end: None,
                frequency: 10.0,
                targets: vec![crate::corridor::Target { point: "ETW_R".into(), alignment: "Main".into() }],
                elevation_targets: vec![],
                regions: vec![],
                slots: Default::default(),
                curve_frequency: None,
            };
            write(p.dir.join("corridor").join(format!("{name}.json")), &serde_json::to_string(&c).unwrap());
        }
        write(p.super_path("Main"), "{}");
        write(p.rail_path("Main"), "{}");

        let d = p.alignment_dependents("Main");
        assert_eq!(d.offsets, ["Off"]);
        assert_eq!(d.profiles, ["FG"]);
        assert_eq!(d.profile_views, ["PV"]);
        assert_eq!(d.sample_lines, ["SL"]);
        assert_eq!(d.section_views, ["SL"]);
        assert_eq!(d.corridors, ["C1", "C2"]);
        assert!(d.superelevation && d.rail_cant);
        assert!(!d.is_empty());
        assert_eq!(
            d.summary(),
            [
                "offset 'Off' (follows it)",
                "profile 'FG'",
                "profile view 'PV'",
                "sample lines 'SL'",
                "section views of 'SL'",
                "corridor 'C1'",
                "corridor 'C2'",
                "its superelevation",
                "its rail cant",
            ]
        );

        // Nothing names Main on the decoys' own alignment.
        let other = p.alignment_dependents("Other");
        assert_eq!(other.profile_views, ["PV2"]);
        assert_eq!(other.section_views, ["SL2"]);
        assert!(!other.superelevation && !other.rail_cant);
        assert!(p.alignment_dependents("Unused").is_empty(), "an unknown alignment has no dependents");
    }

    /// A surface's file: its definition, with an empty TIN so it loads.
    fn surface(p: &Project, name: &str, definition: &str) {
        write(p.dir.join("surface").join(format!("{name}.json")), &format!(r#"{{"name":"{name}","definition":{definition},"tin":{{"vertices":[],"triangles":[]}}}}"#));
    }

    fn corridor(name: &str, alignment: &str, surface: Option<&str>) -> CorridorData {
        CorridorData {
            name: name.into(),
            alignment: alignment.into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: surface.map(str::to_owned),
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        }
    }

    fn prof(alignment: &str, name: &str) -> ProfileData {
        ProfileData {
            name: name.into(),
            alignment: alignment.into(),
            desc: None,
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        }
    }

    /// A profile's users: corridors (by design and as a target), the views
    /// that show it or mark it where they cross, superimposed profiles built
    /// from it, and offset profiles that follow it. Decoys on another
    /// alignment are not named.
    #[test]
    fn every_profile_dependent_is_found_and_the_decoys_are_not() {
        use crate::corridor::{CorridorData, ElevationTarget};
        use crate::profile::{ProfileLink, SuperimposeLink};

        let p = temp("profile");
        p.save_alignment(&line("Main")).unwrap();
        p.save_alignment(&line("Other")).unwrap();
        p.save_profile(&prof("Main", "FG")).unwrap();
        let mut edge = prof("Main", "Edge");
        edge.offset_of = Some(ProfileLink { parent: "FG".into(), dz: -0.5 });
        p.save_profile(&edge).unwrap();
        let mut cross = prof("Other", "Cross");
        cross.superimposed_of = Some(SuperimposeLink { profile: "FG".into(), alignment: "Main".into() });
        p.save_profile(&cross).unwrap();
        p.save_profile(&prof("Other", "Other FG")).unwrap();
        write(
            p.dir.join("profileviews.json"),
            r#"[{"name":"PV","alignment":"Main","origin":[0,0]},
                {"name":"PV2","alignment":"Other","origin":[0,0],"crossings":[{"alignment":"Main","profile":"FG"}]},
                {"name":"PV3","alignment":"Other","origin":[0,0],"crossings":[{"alignment":"Other","profile":"Other FG"}]}]"#,
        );
        // C uses Main's FG as its design profile; D uses it as a target.
        let mut c = CorridorData {
            name: "C".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        write(p.dir.join("corridor").join("C.json"), &serde_json::to_string(&c).unwrap());
        c.name = "D".into();
        c.alignment = "Other".into();
        c.profile = "Other FG".into();
        c.elevation_targets = vec![ElevationTarget { point: "ETW_R".into(), alignment: "Main".into(), profile: "FG".into() }];
        write(p.dir.join("corridor").join("D.json"), &serde_json::to_string(&c).unwrap());

        let d = p.profile_dependents("Main", "FG");
        assert_eq!(d.corridors, ["C", "D"]);
        assert_eq!(d.views, ["PV", "PV2 (Other)"]);
        assert_eq!(d.view_alignments, ["Main", "Other"]);
        assert_eq!(d.superimposed, ["Cross (Other)"]);
        assert_eq!(d.offsets, ["Edge"]);
        assert!(!d.is_empty());
        assert_eq!(
            d.summary(),
            [
                "corridor 'C'",
                "corridor 'D'",
                "profile view 'PV'",
                "profile view 'PV2 (Other)'",
                "superimposed profile 'Cross (Other)'",
                "offset profile 'Edge' (follows it)",
            ]
        );

        // Other FG is used by D alone; both of Other's views draw it (a
        // view draws every profile of its alignment), and PV3 marks it too.
        let other = p.profile_dependents("Other", "Other FG");
        assert_eq!(other.corridors, ["D"]);
        assert_eq!(other.views, ["PV2", "PV3"]);
        assert!(other.superimposed.is_empty());
        assert!(p.profile_dependents("Main", "Unused").is_empty(), "an unknown profile has no dependents");
    }

    /// A surface's users: corridors targeting it, gradings graded to it,
    /// volume surfaces built from it, surface profiles sampled from it,
    /// polyline sections sampled on it, its own grading, and every section
    /// view (which draws every surface). Decoys on another surface are not
    /// named.
    #[test]
    fn every_surface_dependent_is_found_and_the_decoys_are_not() {
        let p = temp("surface");
        p.save_alignment(&line("Main")).unwrap();
        let prof = |name: &str, source: Source| ProfileData {
            name: name.into(),
            alignment: "Main".into(),
            desc: None,
            source,
            pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        p.save_profile(&prof("EG", Source::Surface { surface: "Ground".into(), offset: 0.0 })).unwrap();
        p.save_profile(&prof("FG", Source::Layout)).unwrap();
        surface(&p, "Ground", r#"{"type":"Tin"}"#);
        surface(&p, "Base", r#"{"type":"Tin"}"#);
        surface(&p, "Compare", r#"{"type":"GridVolume","base":"Ground","comparison":"Base","grid":{"ncols":2,"nrows":2,"x0":0,"y0":0,"dx":1,"dy":1,"step":1,"z":[0,0,0,0]}}"#);
        surface(&p, "Top", r#"{"type":"Corridor","corridor":"C"}"#);
        surface(&p, "Pad", r#"{"type":"Grading","grading":"Pad"}"#);
        write(p.dir.join("grading").join("Pad.json"), r#"{"name":"Pad","surface":"Ground"}"#);
        for c in [corridor("C", "Main", Some("Ground")), corridor("D", "Main", Some("Base"))] {
            write(p.dir.join("corridor").join(format!("{}.json", c.name)), &serde_json::to_string(&c).unwrap());
        }
        write(
            p.dir.join("sectionviews.json"),
            r#"[{"alignment":"Main","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1},{"alignment":"Other","group":"SL2","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1}]"#,
        );
        // Two saved polyline sections: one on Ground, one on Base (a decoy).
        write(
            p.dir.join("polysections.json"),
            r#"[{"handle":"1A","surface":"Ground"},{"handle":"2B","surface":"Base"}]"#,
        );

        let d = p.surface_dependents("Ground");
        assert_eq!(d.corridors, ["C"]);
        assert_eq!(d.gradings, ["Pad"]);
        assert_eq!(d.volumes, ["Compare"]);
        assert_eq!(d.profiles, ["EG (Main)"]);
        assert_eq!(d.polyline_sections, ["1A"]);
        assert_eq!(d.grading, None);
        assert_eq!(d.sections, ["Main/SL", "Other/SL2"]);
        assert!(d.is_blocked());
        assert_eq!(
            d.blockers(),
            [
                "corridor 'C' (targets it)",
                "grading 'Pad' (graded to it)",
                "volume surface 'Compare' (built from it)",
                "surface profile 'EG (Main)'",
                "polyline section '1A' (samples it)",
            ]
        );
        assert_eq!(d.affected(), ["section view 'Main/SL'", "section view 'Other/SL2'"]);

        // The decoys: Base has its own corridor and is the volume surface's
        // other source, so the delete of either source is refused for it.
        let base = p.surface_dependents("Base");
        assert_eq!(base.corridors, ["D"]);
        assert_eq!(base.volumes, ["Compare"], "Compare samples Base too");
        assert_eq!(base.polyline_sections, ["2B"], "each section names its own surface");
        // A grading's own surface is refused through RD_PAD's delete.
        let pad = p.surface_dependents("Pad");
        assert_eq!(pad.grading.as_deref(), Some("Pad"));
        assert_eq!(pad.blockers(), ["grading 'Pad' (its own surface; RD_PAD DEL=Pad deletes both)"]);
        assert!(p.surface_dependents("Unused").is_empty(), "an unknown surface has no dependents");
    }

    /// Hunt 3: Delete Surface took a surface a pipe network reads its rims
    /// from (Compute Pipe Network then refused with `No surface 'Pad' in
    /// the project`), and one a river model cuts its sections on. Both
    /// block the delete and are named; a water network's finished surface
    /// counts as well.
    #[test]
    fn a_surface_is_used_by_the_networks_and_river_models_that_read_it() {
        use crate::hydraulics::{pipenet, river, waternet};
        let p = temp("surface-networks");
        surface(&p, "Ground", r#"{"type":"Tin"}"#);
        surface(&p, "Finished", r#"{"type":"Tin"}"#);
        surface(&p, "Other", r#"{"type":"Tin"}"#);
        let net = |surface: &str| pipenet::PipeNetwork { surface: surface.into(), ..Default::default() };
        pipenet::save_network(&p.dir, "Storm 1", &net("ground")).unwrap();
        pipenet::save_network(&p.dir, "Elsewhere", &net("Other")).unwrap();
        let water = pipenet::PipeNetwork { kind: pipenet::NetKind::Water, surface: "Other".into(), water: Some(waternet::WaterSetup { finished: "Finished".into(), ..Default::default() }), ..Default::default() };
        pipenet::save_network(&p.dir, "Main", &water).unwrap();
        river::save_river(&p.dir, "Creek", &river::RiverModel { surface: "Ground".into(), ..Default::default() }).unwrap();

        let d = p.surface_dependents("Ground");
        assert_eq!((d.networks.as_slice(), d.rivers.as_slice()), (&["Storm 1".to_owned()][..], &["Creek".to_owned()][..]));
        assert_eq!(d.blockers(), ["pipe network 'Storm 1' (its rims and cover are read from it)", "river model 'Creek' (its cross sections are cut on it)"]);
        assert!(d.is_blocked());
        assert_eq!(p.surface_dependents("Finished").networks, ["Main"], "a water network's finished surface");
        assert_eq!(p.surface_dependents("Other").networks, ["Elsewhere", "Main"]);
    }

    /// A corridor's users: the surfaces built from it, and the section views
    /// of its alignment (which draw its top). Another alignment's views and
    /// corridor surfaces are not named.
    #[test]
    fn every_corridor_dependent_is_found_and_the_decoys_are_not() {
        let p = temp("corridor-dependents");
        for c in [corridor("C", "Main", None), corridor("C2", "Other", None)] {
            write(p.dir.join("corridor").join(format!("{}.json", c.name)), &serde_json::to_string(&c).unwrap());
        }
        surface(&p, "Top", r#"{"type":"Corridor","corridor":"C"}"#);
        surface(&p, "Other Top", r#"{"type":"Corridor","corridor":"C2"}"#);
        write(
            p.dir.join("sectionviews.json"),
            r#"[{"alignment":"Main","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1},{"alignment":"Other","group":"SL2","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1}]"#,
        );

        let d = p.corridor_dependents("C");
        assert_eq!(d.surfaces, ["Top"]);
        assert_eq!(d.sections, ["Main/SL"]);
        assert!(d.is_blocked());
        assert_eq!(d.blockers(), ["corridor surface 'Top' (built from it)"]);
        assert_eq!(d.affected(), ["section view 'Main/SL'"]);

        let other = p.corridor_dependents("C2");
        assert_eq!(other.surfaces, ["Other Top"]);
        assert_eq!(other.sections, ["Other/SL2"]);
        assert!(p.corridor_dependents("Unused").is_empty(), "an unknown corridor has no dependents");
    }
}
