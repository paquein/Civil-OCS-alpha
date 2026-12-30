// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_SURFRESTORE`: put a deleted surface back from `surface/deleted/`
//! through the project's version history.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The bare `RD_SURFRESTORE` dialog: the deleted surfaces, newest first,
/// each with the time its file was moved to `surface/deleted/`. OK restores
/// the chosen one with no pick; Cancel changes nothing.
struct SurfRestoreDialog {
    /// The stored names, in the dropdown's order.
    names: Vec<String>,
    /// The dropdown's labels: the name and the time it was deleted.
    labels: Vec<String>,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `AlignDeleteDialog`).
    closed: bool,
}

impl SurfRestoreDialog {
    fn new(deleted: Vec<civil_engine::history::DeletedItem>) -> Self {
        let names: Vec<String> = deleted.iter().map(|d| d.name.clone()).collect();
        let labels = deleted.iter().map(|d| format!("{}  ·  {}", d.name, civil_engine::format::local_time(&d.time))).collect();
        Self { names, labels, choice: 0, error: None, closed: false }
    }

    /// `None` when the project has no deleted surface.
    fn from_project(p: &Project) -> Option<Self> {
        let deleted = civil_engine::history::deleted_surfaces(&p.core());
        (!deleted.is_empty()).then(|| Self::new(deleted))
    }

    fn chosen(&self) -> &str {
        &self.names[self.choice]
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Restore Surface").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Puts a deleted surface and its labels back from surface/deleted/, newest first. \
                   Its drawing is redrawn with no command. A name the project has now can't be restored."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "surface".into(),
            label: "Deleted surface:".into(),
            options: self.labels.clone(),
            default_index: self.choice,
        })
        .submit_label("Restore")
    }

    /// Keep the submitted choice. A name the typed line can't carry keeps
    /// the dialog open with the error.
    fn take_choice(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<(), String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.names.len() {
                self.choice = *index;
            }
        }
        let n = self.chosen();
        if n.trim() != n || n.is_empty() {
            return Err(format!("'{n}': the typed line can't carry this surface's name (it has spaces at its ends)"));
        }
        Ok(())
    }
}

impl InteractiveCommand for SurfRestoreDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFRESTORE  {e}. Fix the values:"),
            None => "RD_SURFRESTORE  Restore a deleted surface:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take_choice(&values) {
            Ok(()) => {
                self.error = None;
                self.closed = true;
                CommandStep::Dispatch(format!("RD_SURFRESTORE {}", self.chosen()))
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_SURFRESTORE <name>`: put a surface deleted with `RD_SURFDELETE` back
/// from `surface/deleted/`, recording the restore as a version-history save
/// first so the drawing is redrawn with no command. Refused when the
/// project has a surface of that name now. Bare, a dialog lists the deleted
/// surfaces with the time each was deleted, and Restore puts the chosen one
/// back with no pick after. With nothing deleted it says so.
pub fn surf_restore(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match SurfRestoreDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no deleted surfaces to restore.", p.name)),
            };
        }
        let recorded = civil_engine::history::apply_surface_restore(&p.core(), args.trim(), "RD_SURFRESTORE")?;
        host.push_info(&format!(
            "Civil-OCS: restored surface '{}' from {}.",
            recorded.applied.name,
            recorded.applied.bin.display()
        ));
        host.push_output("  Its drawing is redrawn with no command.");
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};

    fn surface(p: &Project, name: &str) {
        p.save_surface(&SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin: Tin::default(),
        })
        .unwrap();
    }

    fn submit(d: &mut SurfRestoreDialog, choice: Option<usize>) -> CommandStep {
        let values = choice
            .map(|i| [("surface".to_string(), DialogValue::Choice { index: i, text: String::new() })])
            .into_iter()
            .flatten()
            .collect();
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    /// With nothing deleted there is no dialog; a deleted surface is listed
    /// with its time, and Restore dispatches the typed line (no pick after).
    #[test]
    fn surf_restore_dialog_lists_deleted_surfaces_and_dispatches() {
        let p = crate::project::tests::temp_project("surfrestore-dlg");
        assert!(SurfRestoreDialog::from_project(&p).is_none(), "nothing deleted: no dialog");

        // A deleted surface, as RD_SURFDELETE leaves it.
        surface(&p, "Ground");
        civil_engine::history::apply_surface_delete(&p.core(), "Ground", "RD_SURFDELETE").unwrap();

        let mut d = SurfRestoreDialog::from_project(&p).unwrap();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Restore Surface", "Restore"));
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "surface" => Some(options.clone()),
            _ => None,
        });
        let options = options.expect("the dropdown");
        assert_eq!(options.len(), 1);
        assert!(options[0].starts_with("Ground  ·  "), "the name and time: {}", options[0]);
        // The time in local time (hunt 5, answer 2): `2026-12-02 14:03:09`.
        let time = options[0].rsplit("  ·  ").next().unwrap();
        assert!(time.len() == 19 && !time.contains(['T', 'Z']), "the time is written, local: {}", options[0]);

        match submit(&mut d, Some(0)) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_SURFRESTORE Ground"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Cancel ends it.
        let mut d = SurfRestoreDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A deleted name the typed line can't carry keeps the dialog open.
    #[test]
    fn surf_restore_dialog_keeps_a_name_with_spaces_at_its_ends() {
        let p = crate::project::tests::temp_project("surfrestore-dlg-pad");
        let bin = p.dir.join("surface").join("deleted");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join(" Pad.json"),
            r#"{"name":" Pad","definition":{"type":"Tin"},"tin":{"vertices":[],"triangles":[]}}"#,
        )
        .unwrap();

        let mut d = SurfRestoreDialog::from_project(&p).unwrap();
        assert!(matches!(submit(&mut d, Some(0)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "the dialog stays open");
        assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);
        let _ = std::fs::remove_dir_all(&p.dir);
    }
}
