// SPDX-License-Identifier: GPL-3.0-only
//! Where Open CAD Studio has the buttons the editor windows send the user
//! to. A window cannot start a drawing command, so its text names the
//! button: by its ribbon path, never by a command to type (workflow pass,
//! B5).
//!
//! The editor does not link the ribbon crate (that would pull the plugin
//! API into this program), so the paths are written out here, one line per
//! button, each with the command the button runs. A test in `civil_plugin`
//! (`workflow_hunt::the_editor_names_ocs_buttons_as_the_ribbon_has_them`)
//! reads these lines and holds every path against `civil_ribbon`; another
//! one there keeps every other string of this crate free of the name of a
//! command that has a button. This file is the only place they stand.
//!
//! The engine's own texts (a report source's notes, its errors, what a
//! source's rows are) name a command where the plugin names its button
//! (`The project has no parcels (RD_PARCEL).`). A window that shows one
//! passes it through [`name_the_buttons`], which words it as the plugin
//! does: the rule is the engine's, the paths are [`ENGINE_NAMES`]. A third
//! test there (`the_editor_words_the_engines_texts_as_the_plugin_does`)
//! holds the table against every text of the engine.

/// One ribbon button: the command it runs and `<tab> › <group> › [<menu>
/// ›] <button>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place(&'static str, &'static str);

pub const CREATE_CORRIDOR: Place = Place("RD_CORRIDOR", "Road Design › Corridors › Create Corridor");
pub const EDIT_CORRIDOR: Place = Place("RD_CORREDIT", "Road Design › Corridors › Edit Corridor");
pub const COMPOSER: Place = Place("RD_COMPOSER", "Road Design › Assemblies › Assembly Composer");
pub const INSERT_ASSEMBLY: Place = Place("RD_ASSEMBLYINSERT", "Road Design › Assemblies › Insert Assembly");
pub const APPLY_PI_TABLE: Place = Place("RD_ALIGNREDRAW", "Road Design › Alignments › Modify › Apply PI Table File");
pub const SECTION_VIEWER: Place = Place("RD_SECTIONWINDOW", "Road Design › Cross Sections › Section Viewer");
pub const PROJECT_OBJECTS: Place = Place("RD_SECTIONPROJECT", "Road Design › Cross Sections › Section Views › Project Objects into Views");
pub const REBUILD: Place = Place("RD_REBUILD", "Civil-OCS › Update › Rebuild Out of Date");
pub const IMAGERY: Place = Place("RD_IMAGERY", "Survey & Ground › Imagery › Aerial Imagery…");
pub const PIPE_NETWORK: Place = Place("RD_PIPENET", "Site & Utilities › Pipe Networks › Pipe Network");
pub const LOWER_WATER_PIPE: Place = Place("RD_WATERLOWER", "Site & Utilities › Water Networks › Modify › Lower Water Pipe");

/// The buttons of the commands the engine's texts name, for
/// [`name_the_buttons`]. The test named above prints the line to add when
/// an engine text names a command this table does not have.
pub const ENGINE_NAMES: &[Place] = &[
    Place("RD_ALIGNSTATION", "Road Design › Alignments › Modify › Stations & Equations"),
    Place("RD_CONFLICTS", "Site & Utilities › Pipe Networks › Conflict Check"),
    Place("RD_CORRDELETE", "Road Design › Corridors › Manage › Delete Corridor"),
    Place("RD_CORRRESTORE", "Road Design › Corridors › Manage › Restore Corridor"),
    Place("RD_CORRSPLIT", "Road Design › Corridors › Regions › Split Region"),
    Place("RD_CULDESAC", "Road Design › Corridors › New Intersection › Create Cul-de-sac"),
    Place("RD_FEATGRADE", "Site & Utilities › Grading › New Grading › Grade from Feature Line"),
    Place("RD_FEATLINE", "Site & Utilities › Grading › New Grading › Create Feature Line"),
    Place("RD_HYDROCALC", "Site & Utilities › Channels & Drainage › Hydraulics Calculator"),
    Place("RD_INTERSECTION", "Road Design › Corridors › New Intersection › Create Intersection"),
    Place("RD_PARCEL", "Site & Utilities › Parcels › New Parcels › Create Parcels"),
    Place("RD_PIPEFLOW", "Site & Utilities › Pipe Networks › Flows › Pipe Flows"),
    Place("RD_PIPERUN", "Site & Utilities › Pipe Networks › Compute Pipe Network"),
    Place("RD_REPORTCREATE", "Quantities & Sheets › Reports › My Reports › Report Creator"),
    Place("RD_RIVER", "Site & Utilities › Channels & Drainage › River Model"),
    Place("RD_RIVERRUN", "Site & Utilities › Channels & Drainage › Compute River"),
    Place("RD_SAMPLELINES", "Road Design › Cross Sections › Sample Lines"),
    Place("RD_SUPEREDIT", "Road Design › Superelevation › Superelevation Table"),
    Place("RD_SUPERELEV", "Road Design › Superelevation › Calculate › Calculate Superelevation"),
    Place("RD_SURFDELETE", "Survey & Ground › Surfaces › Manage › Delete Surface"),
    Place("RD_SURFRESTORE", "Survey & Ground › Surfaces › Manage › Restore Surface"),
    Place("RD_SURFVOLGRID", "Quantities & Sheets › Quantity Takeoff › Surface Volumes › Grid Volume Surface"),
    Place("RD_SURFVOLTIN", "Quantities & Sheets › Quantity Takeoff › Surface Volumes › TIN Volume Surface"),
    Place("RD_TRAVADJUST", "Survey & Ground › Survey › Modify › Adjust Traverse"),
    Place("RD_TRAVERSE", "Survey & Ground › Survey › New Traverse › Create Traverse"),
    Place("RD_WATERRUN", "Site & Utilities › Water Networks › Compute Water Network"),
    Place("RD_WATERSOURCE", "Site & Utilities › Water Networks › Water Sources"),
];

/// An engine text as the user reads it in a window: a command named for
/// its tool reads as its button's ribbon path, as in OCS
/// ([`civil_engine::button_names::name_the_buttons`]). Only a command
/// after a typed `KEY=`, one followed by its arguments and one with no
/// button stay.
pub fn name_the_buttons(text: &str) -> String {
    if !text.contains("RD_") {
        return text.to_owned();
    }
    let named = [CREATE_CORRIDOR, EDIT_CORRIDOR, COMPOSER, INSERT_ASSEMBLY, APPLY_PI_TABLE, SECTION_VIEWER, PROJECT_OBJECTS, REBUILD, IMAGERY, PIPE_NETWORK, LOWER_WATER_PIPE];
    civil_engine::button_names::name_the_buttons(text, &|name| ENGINE_NAMES.iter().chain(&named).find(|place| place.0 == name).map(|place| place.1.to_owned()))
}

impl Place {
    /// `<tab> › <group> › <button>`, with the menu before a menu entry.
    pub fn path(self) -> &'static str {
        self.1
    }

    /// The command the button runs.
    pub fn command(self) -> &'static str {
        self.0
    }

    /// The button's own name, as the ribbon shows it.
    pub fn label(self) -> &'static str {
        self.1.rsplit(" › ").next().unwrap_or(self.1)
    }

    /// `<tab> › <group>`: where to look, when the button is named beside it.
    pub fn group(self) -> String {
        self.1.split(" › ").take(2).collect::<Vec<_>>().join(" › ")
    }

    /// The window's closing line after a Save that leaves this button as
    /// the next thing to press: `Next: Create Corridor (OCS: Road Design ›
    /// Corridors).`
    pub fn next_line(self) -> String {
        format!("Next: {} (OCS: {}).", self.label(), self.group())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_gives_its_label_its_group_and_the_next_line() {
        assert_eq!(CREATE_CORRIDOR.label(), "Create Corridor");
        assert_eq!(CREATE_CORRIDOR.group(), "Road Design › Corridors");
        assert_eq!(CREATE_CORRIDOR.next_line(), "Next: Create Corridor (OCS: Road Design › Corridors).");
        assert_eq!(APPLY_PI_TABLE.label(), "Apply PI Table File");
        assert_eq!(APPLY_PI_TABLE.group(), "Road Design › Alignments");
    }

    /// An engine text reads with the button's path where it names a
    /// command for its tool; what is typed stays.
    #[test]
    fn an_engine_text_names_the_button() {
        assert_eq!(name_the_buttons("The project has no parcels (RD_PARCEL)."), "The project has no parcels (Site & Utilities › Parcels › New Parcels › Create Parcels).");
        assert_eq!(name_the_buttons("'A' has no corridor (RD_CORRIDOR)"), format!("'A' has no corridor ({})", CREATE_CORRIDOR.path()));
        assert_eq!(name_the_buttons("every computed pipe network (RD_PIPEFLOW, RD_PIPERUN)"), "every computed pipe network (Site & Utilities › Pipe Networks › Flows › Pipe Flows, Site & Utilities › Pipe Networks › Compute Pipe Network)");
        assert_eq!(name_the_buttons("change EQ= (RD_ALIGNSTATION)"), "change EQ= (RD_ALIGNSTATION)", "after a typed key");
        assert_eq!(name_the_buttons("Saved Main Road"), "Saved Main Road");
    }
}
