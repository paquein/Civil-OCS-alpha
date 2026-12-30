// SPDX-License-Identifier: LGPL-2.1-or-later
//! Civil-OCS civil engine, headless: alignments, profiles, surfaces,
//! corridors, quantities. The alignment and profile geometry and the LandXML
//! reading are ported from Hakan Seven's FreeCAD Road workbench
//! (https://github.com/HakanSeven12/Road) and stay LGPL-2.1-or-later; files
//! with no Road origin are GPL-3.0-or-later (see each file's SPDX line).
//!
//! Coordinates follow Road and LandXML: a point is (northing, easting). The
//! plugin swaps them to CAD (x = easting, y = northing) when it draws. Angles
//! are radians in that same frame, so a direction is the azimuth from north,
//! clockwise.

pub mod paths;
pub mod parcel;
pub mod alignment;
pub mod balance;
pub mod button_names;
pub use alignment::tangent_rebuild;
mod point;
pub mod coords;
pub mod damaged;
pub mod datarefs;
pub mod dependents;
pub mod drainage;
pub mod edit_session;
pub mod figures;
pub mod finite;
pub mod format;
pub mod featgrade;
pub mod featureline;
pub mod grading;
pub mod composer_import;
pub mod corridor;
pub mod corridor_cut;
pub mod corridor_edge;
pub mod corridor_inputs;
pub mod corridor_plan;
pub mod corridor_region_edit;
pub mod corridor_slot_edit;
pub mod corridor_slots;
pub mod corridor_state;
pub mod corridor_style;
pub mod history;
pub mod hydraulics;
pub mod intersection;
pub mod masshaul;
pub mod names;
pub mod pi_table;
pub mod plan_production;
pub mod pkt;
pub mod points;
pub mod profile;
pub mod profile_best_fit;
pub mod profile_design;
pub mod profile_designer;
pub mod profile_edit;
pub mod profile_edit_session;
pub mod profile_layout;
pub mod project;
pub mod project_assemblies;
pub mod region_color;
pub mod region_live;
pub mod report;
pub mod report_creator;
pub mod report_sources;
mod project_rename;
pub mod rename_follow;
pub mod save_review;
pub mod section;
pub mod section_project;
pub mod section_live;
pub mod sight;
pub mod starter;
pub mod subassembly;
pub mod rail_cant;
pub mod rme;
pub mod rme_corridor;
pub mod superelevation;
pub mod superimpose;
pub mod survey;
pub mod surface_state;
pub mod surface;
#[doc(hidden)]
pub mod plan_images;
pub mod test_support;
pub mod update;
pub mod view;
pub mod widening;

pub use point::Point;

/// Engine error. Road raises `ValueError` with a message; so do we.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error(msg.into()))
}
