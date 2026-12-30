//! `RD_` commands. Each takes the full command line; arguments follow the
//! verb (`RD_PROJECT My Job`, `RD_ALIGNDRAW Main Road`).

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, DesignSpeed, Element, OffsetOf};
use civil_engine::names::{find_named, find_stored};
use civil_engine::superelevation::SuperelevationSettings;
use civil_engine::Point;
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand, PreviewWire};

use civil_engine::pi_table as pitable;
use crate::draw::{self, Tag};
use crate::report;
use crate::project::{self, Project, Settings};

mod common;
mod dialog_rules;
mod project_io;
pub(crate) use common::{name_the_buttons, needs_door, say_the_buttons, command_save_label, point_save_label, project_door};
#[cfg(test)]
pub(crate) use common::{NO_PROJECT_OK, TYPED_ONLY};
mod landxml_pick;
mod coord_pick;
mod label_size;
mod grip_style;
mod grip_pis;
mod region_grips;
mod profile_grips;
mod edge_grips;
mod section_grips;
mod forms;
pub use region_grips::corr_grips;
pub use edge_grips::corr_edge;
mod alignment;
mod alignment_edit;
mod alignment_add;
mod align_ticks;
mod ticklist;
mod group_pick;
mod list_dialog;
#[cfg(test)]
mod batch14_hunt;
#[cfg(test)]
mod night_hunt;
#[cfg(test)]
mod hunt2_tests;
#[cfg(test)]
mod points_history_hunt;
#[cfg(test)]
mod command_history_hunt;
mod alignment_bestfit;
mod layout_align;
mod points;
mod figures;
mod surface;
mod surface_edit;
mod surface_objects;
mod surface_dem;
mod surface_voltin;
mod surface_delete;
mod batch_delete;
mod surface_restore;
mod grading;
mod profile;
mod prof_spec_check;
mod profile_bestfit;
mod profile_layout;
mod profelements;
mod prof_view_style;
mod prof_view_batch;
mod quick_profile;
mod water_drop;
mod catchment;
mod rail_cant;
mod align_from_corr;
mod corridor;
mod drainage;
mod super_view;
mod assembly_insert;
mod imagery;
mod terrain;
mod las_import;
mod corridor_delete;
mod corridor_hatch;
mod corridor_hatch_legend;
mod corridor_region;
mod corridor_region_dialog;
mod corridor_style;
mod corridor_restore;
mod restore;
pub use restore::restore;
mod corridor_edit;
mod intersection;
mod sections;
mod sample_edit;
mod mass_haul;
mod plan_production;
mod rme_export;
mod datarefs;
mod section_project;
mod polysection;
#[cfg(test)]
mod sections_hunt;
#[cfg(test)]
mod basic_road_hunt;
#[cfg(test)]
mod profiles_hunt;
#[cfg(test)]
mod dialogs_hunt;
#[cfg(test)]
mod dialogs4_hunt;
#[cfg(test)]
mod selection_hunt;
#[cfg(test)]
mod context_hunt;
#[cfg(test)]
mod no_project_hunt;
#[cfg(test)]
mod needs_hunt;
#[cfg(test)]
mod stations_hunt;
#[cfg(test)]
mod workflow_hunt;
#[cfg(test)]
mod working_hunt;
#[cfg(test)]
mod hunt3_tests;
#[cfg(test)]
mod hunt4_tests;
#[cfg(test)]
mod hunt5_tests;
#[cfg(test)]
mod degenerate_hunt;
#[cfg(test)]
mod oldfiles_hunt;
#[cfg(test)]
mod nonfinite_hunt;
#[cfg(test)]
mod prof_cmds_hunt;
#[cfg(test)]
mod list_cmds_hunt;
#[cfg(test)]
mod window_cmds_hunt;
#[cfg(test)]
mod grading_hunt;
#[cfg(test)]
mod alignments_hunt;
#[cfg(test)]
mod corridors_hunt;
#[cfg(test)]
mod rme_export_e2e;
#[cfg(test)]
mod labels_hunt;
#[cfg(test)]
mod reports_hunt;
#[cfg(test)]
mod real_world_hunt;
#[cfg(test)]
mod copies_hunt;
#[cfg(test)]
mod copies_hunt_hydro;
#[cfg(test)]
mod copies_hunt_script;
mod reports;
mod rpt;
mod rpt_creator;
mod hydro;
mod utildesign;
mod river;
mod pipes;
mod water;
mod conflicts;
mod runoff;
mod sight;
mod rename;
mod undraw;
mod rebuild;
mod object_tools;
mod featline;
mod parcels;
mod survey;
/// The survey layers (`draw::LAYER_COLORS`).
pub(crate) mod survey_layers {
    pub(crate) const TRAV: &str = super::survey::LAYER_SURV_TRAV;
    pub(crate) const SETUP: &str = super::survey::LAYER_SURV_SETUP;
}

use common::*;
pub(crate) use common::{carry_selection, keyword_aliases, note_working, set_running, set_selection_taken, take_run_next, undo_cmd, undo_label, working_selection};
pub(crate) use dialog_rules::{polished, set_selection, Selection};
use rebuild::*;
pub use project_io::*;
pub use label_size::label_size;
pub use grip_style::grip_style;
pub use grip_pis::*;
pub use alignment::*;
pub use alignment_edit::*;
pub use alignment_add::*;
pub use alignment_bestfit::*;
pub use layout_align::*;
pub use points::*;
pub use figures::*;
pub use surface::*;
pub use surface_edit::*;
pub use surface_objects::*;
pub use surface_dem::*;
pub use surface_voltin::*;
pub use surface_delete::*;
pub use surface_restore::*;
pub use grading::*;
pub use featline::{feat_line, feat_edit, feat_grade, feat_volume, feat_delete, feat_list};
pub use survey::{trav_cmd, trav_adjust, trav_points, trav_report, trav_draw, trav_list, trav_delete};
pub use parcels::{parcel_cmd, parcel_sub, parcel_edit, parcel_label, parcel_table, parcel_report, parcel_list, parcel_delete};
pub use profile::*;
pub use prof_spec_check::*;
pub use profile_bestfit::*;
pub use profile_layout::*;
pub(crate) use profile::view_entities_from;
pub use profelements::*;
pub use prof_view_style::*;
pub use prof_view_batch::prof_view_batch;
pub use quick_profile::*;
pub use water_drop::*;
pub use rail_cant::rail_cant;
pub use catchment::*;
pub use align_from_corr::*;
/// Only the corridor tests call `corridor_tops` through this module.
#[cfg(test)]
pub(crate) use corridor::{corridor_sections, corridor_tops};
pub(crate) use corridor::{rebuild_corridor, Rebuilt};
pub(crate) use surface::surface_drawing;
pub use corridor::*;
pub use drainage::*;
pub use super_view::*;
pub use assembly_insert::*;
pub use imagery::*;
pub use terrain::*;
pub use las_import::las_import;
pub use corridor_delete::*;
pub use corridor_hatch::corr_hatch;
pub use corridor_hatch_legend::corr_hatch_legend;
pub use corridor_region::corr_region;
pub use corridor_region_dialog::{corr_add_region, corr_edit_region, corr_split};
pub use corridor_style::corr_style;
pub use corridor_restore::*;
pub use corridor_edit::*;
pub use intersection::{culdesac, intersection};
pub use sections::*;
pub use sample_edit::sample_line_edit;
pub use mass_haul::{mass_haul, recorded_mass_haul_entities};
pub use plan_production::{sheets, view_frames};
pub use rme_export::rme_export;
pub use datarefs::data_ref;
pub(crate) use datarefs::stale_note as dataref_stale_note;
pub use section_project::*;
pub use polysection::*;
pub use reports::*;
pub use rpt::{reports, rpt};
pub use rpt_creator::{report_create, report_run};
pub use hydro::hydro_calc;
pub use utildesign::util_design;
pub use river::{river_cmd, river_run};
pub use pipes::{pipe_add, pipe_del, pipe_draw, pipe_edit, pipe_flow, pipe_net, pipe_run, struct_add, struct_edit};
pub use runoff::{idf_cmd, pipe_catch};
pub use water::{water_demand, water_fit, water_lower, water_run, water_source};
pub use conflicts::conflicts;
#[cfg(test)]
pub(crate) use rpt::{def_of as report_def, DEFS as REPORT_DEFS};
pub use sight::*;
pub use rename::*;
pub use undraw::*;
pub use object_tools::{object_edit, object_erase, object_move, object_offset, object_verb};
pub(crate) use points::PointDrawer;
pub use rebuild::{auto_rebuild, rebuild};
pub(crate) use rebuild::corridor_label;

#[cfg(test)]
use ocs_plugin_api::host::BuiltinPlugin as _;

/// Run `line` bare on a temporary project through the plugin's dispatch,
/// for the ribbon tests: true when `dispatch` knew the command and ran it.
/// Bare superelevation commands stop at their dialog or pick, which the
/// fake host records; nothing opens a window in a test build.
#[cfg(test)]
pub(crate) fn dispatched_on_a_project(line: &str) -> bool {
    // Same lock order as the dialog hunt (`with_config`, then the flag):
    // taking them the other way round could deadlock against a parallel test.
    let p = profiles_hunt::hunt_project("ribbon-dispatch", 400.0, false, 10.0);
    let mut host = profiles_hunt::TestHost::new();
    profiles_hunt::with_config(&p, || {
        let _flags = crate::panels::FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::CivilPlugin::new().dispatch(&mut host, line)
    })
}
