// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRRESTORE`: put a deleted corridor back from `corridor/deleted/`
//! through the project's version history.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The bare `RD_CORRRESTORE` dialog: the deleted corridors, newest first,
/// each with the time its file was moved to `corridor/deleted/`. OK restores
/// the chosen one with no pick; Cancel changes nothing.
struct CorrRestoreDialog {
    /// The stored names, in the dropdown's order.
    names: Vec<String>,
    /// The dropdown's labels: the name and the time it was deleted.
    labels: Vec<String>,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `AlignDeleteDialog`).
    closed: bool,
}

impl CorrRestoreDialog {
    fn new(deleted: Vec<civil_engine::history::DeletedItem>) -> Self {
        let names: Vec<String> = deleted.iter().map(|d| d.name.clone()).collect();
        let labels = deleted.iter().map(|d| format!("{}  ·  {}", d.name, civil_engine::format::local_time(&d.time))).collect();
        Self { names, labels, choice: 0, error: None, closed: false }
    }

    /// `None` when the project has no deleted corridor.
    fn from_project(p: &Project) -> Option<Self> {
        let deleted = civil_engine::history::deleted_corridors(&p.core());
        (!deleted.is_empty()).then(|| Self::new(deleted))
    }

    fn chosen(&self) -> &str {
        &self.names[self.choice]
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Restore Corridor").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Puts a deleted corridor back from corridor/deleted/, newest first. \
                   It is rebuilt and drawn with no command. A name the project has now can't be restored."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "corridor".into(),
            label: "Deleted corridor:".into(),
            options: self.labels.clone(),
            default_index: self.choice,
        })
        .submit_label("Restore")
    }

    /// Keep the submitted choice. A name the typed line can't carry keeps
    /// the dialog open with the error.
    fn take_choice(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<(), String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.names.len() {
                self.choice = *index;
            }
        }
        let n = self.chosen();
        if n.trim() != n || n.is_empty() {
            return Err(format!("'{n}': the typed line can't carry this corridor's name (it has spaces at its ends)"));
        }
        Ok(())
    }
}

impl InteractiveCommand for CorrRestoreDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_CORRRESTORE  {e}. Fix the values:"),
            None => "RD_CORRRESTORE  Restore a deleted corridor:".into(),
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
                CommandStep::Dispatch(format!("RD_CORRRESTORE {}", self.chosen()))
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_CORRRESTORE <name>`: put a corridor deleted with `RD_CORRDELETE`
/// back from `corridor/deleted/`, recording the restore as a version-history
/// save first so it is rebuilt and drawn with no command. Refused when the
/// project has a corridor of that name now. Bare, a dialog lists the deleted
/// corridors with the time each was deleted, and Restore puts the chosen one
/// back with no pick after. With nothing deleted it says so.
pub fn corr_restore(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match CorrRestoreDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no deleted corridors to restore.", p.name)),
            };
        }
        let recorded = civil_engine::history::apply_corridor_restore(&p.core(), args.trim(), "RD_CORRRESTORE")?;
        host.push_info(&format!(
            "Civil-OCS: restored corridor '{}' from {}.",
            recorded.applied.name,
            recorded.applied.bin.display()
        ));
        host.push_output("  It is rebuilt and drawn with no command.");
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::corridor::CorridorData;

    fn corridor(p: &Project, name: &str) {
        p.save_corridor(&CorridorData {
            name: name.into(),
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
        })
        .unwrap();
    }

    fn submit(d: &mut CorrRestoreDialog, choice: Option<usize>) -> CommandStep {
        let values = choice
            .map(|i| [("corridor".to_string(), DialogValue::Choice { index: i, text: String::new() })])
            .into_iter()
            .flatten()
            .collect();
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    /// With nothing deleted there is no dialog; a deleted corridor is listed
    /// with its time, and Restore dispatches the typed line (no pick after).
    #[test]
    fn corr_restore_dialog_lists_deleted_corridors_and_dispatches() {
        let p = crate::project::tests::temp_project("corrrestore-dlg");
        assert!(CorrRestoreDialog::from_project(&p).is_none(), "nothing deleted: no dialog");

        corridor(&p, "Main Road");
        civil_engine::history::apply_corridor_delete(&p.core(), "Main Road", "RD_CORRDELETE").unwrap();

        let mut d = CorrRestoreDialog::from_project(&p).unwrap();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Restore Corridor", "Restore"));
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "corridor" => Some(options.clone()),
            _ => None,
        });
        let options = options.expect("the dropdown");
        assert_eq!(options.len(), 1);
        assert!(options[0].starts_with("Main Road  ·  "), "the name and time: {}", options[0]);

        match submit(&mut d, Some(0)) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_CORRRESTORE Main Road"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Cancel ends it.
        let mut d = CorrRestoreDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        let _ = std::fs::remove_dir_all(&p.dir);
    }
}
