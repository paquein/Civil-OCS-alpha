// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORREDIT`: open a corridor in the Subassembly Composer, on its
//! Corridor tab (Civil 3D's Corridor Properties, Parameters tab).

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The bare `RD_CORREDIT` dialog when the project has several corridors:
/// which one to open. OK dispatches the typed form, so the window opens
/// through the same path as the typed command, with no pick after. Cancel
/// opens nothing.
struct CorrEditDialog {
    corridors: Vec<String>,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl CorrEditDialog {
    fn new(corridors: Vec<String>) -> Self {
        Self { corridors, choice: 0, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Edit Corridor").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not opened: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice {
            id: "corridor".into(),
            label: "Corridor:".into(),
            options: self.corridors.clone(),
            default_index: self.choice,
        })
        .with_control(DialogControl::InfoText {
            text: "Opens the corridor in the Assembly Composer, on its Corridor tab: its baseline, profile and surface, \
                   its regions with their assemblies and frequencies, and each region's targets and parameter overrides. \
                   Nothing in the project changes until Save in that window."
                .into(),
            align_h: None,
        })
        .submit_label("Open")
    }

    /// Keep the submitted choice, then the line to dispatch for it. A name
    /// the typed line can't carry keeps the dialog open with the error.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                self.choice = *index;
            }
        }
        let name = self.corridors[self.choice].as_str();
        if name.trim() != name || name.is_empty() {
            return Err(format!("'{name}': the typed line can't carry this corridor's name (it has spaces at its ends)"));
        }
        Ok(format!("RD_CORREDIT {name}"))
    }
}

impl InteractiveCommand for CorrEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_CORREDIT  {e}. Fix the values:"),
            None => "RD_CORREDIT  Choose the corridor:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_CORREDIT [corridor]`: open the corridor in the Subassembly Composer
/// on its Corridor tab (`civil-editor --composer --tab corridor --corridor
/// <name> --project <folder>`). Bare, with a corridor (or an alignment
/// that has one corridor) selected it opens that one, and with a selected
/// alignment that has none it says `'<alignment>' has no corridor yet.`;
/// with nothing selected and one corridor in the project it opens that
/// one; with several a dialog asks which, and its OK takes no pick; with
/// none it says so. The command changes nothing: the window
/// writes the project on its own Save.
pub fn corr_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let corridors: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        // F1.5: `STATION=` opens the composer on the region there.
        let mut station = None;
        let mut words: Vec<&str> = Vec::new();
        for w in args.split_whitespace() {
            match w.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("STATION") => station = Some(parse_station(v).map_err(|e| format!("STATION={v}: {e}"))?),
                _ => words.push(w),
            }
        }
        let typed = words.join(" ");
        let typed = typed.as_str();
        if station.is_some() && typed.is_empty() {
            return Err("STATION= needs the corridor's name: RD_CORREDIT <corridor> STATION=<sta>".into());
        }
        if !typed.is_empty() {
            let names: Vec<&str> = corridors.iter().map(String::as_str).collect();
            let i = find_named(&names, typed).ok_or_else(|| {
                format!(
                    "No corridor named '{typed}' (corridors: {}).{}",
                    if names.is_empty() { "none".to_string() } else { names.join(", ") },
                    civil_engine::project::unreadable_note("corridor", &p.damaged_corridor_files())
                )
            })?;
            return open_corridor_at(host, &p, &corridors[i], station);
        }
        // The corridor selected in the drawing (or the only one on the
        // selected alignment) opens without the list.
        let selected = crate::panels::selected(host, &p);
        if let Some(name) = selected.corridor {
            return open_corridor_tab(host, &p, &name);
        }
        // A4: the selection names a road with no corridor. Say so: opening
        // the project's only corridor here would open another road than
        // the one selected. (With several corridors on it, the list.)
        // The refusal has the button (batch 4): Create Corridor…, whose
        // dialog opens on the selected alignment (carried to it, since the
        // host empties the selection first: `common::carry_selection`).
        if let Some(refusal) = selected.alignment.as_deref().and_then(|a| no_corridor_yet(&p, a)) {
            return needs(host, "RD_CORRIDOR", &format!("{refusal} Create one"));
        }
        match corridors.len() {
            0 => Err(Need::Corridor.line()),
            1 => open_corridor_tab(host, &p, &corridors[0]),
            _ => {
                host.start_interactive(crate::commands::polished(Box::new(CorrEditDialog::new(corridors))));
                Ok(())
            }
        }
    });
}

/// `'<alignment>' has no corridor yet.` when no corridor of the project is
/// on `alignment` (A4): what Edit Corridor and the Section Viewer say for
/// a selected alignment that has none.
pub(super) fn no_corridor_yet(p: &Project, alignment: &str) -> Option<String> {
    let none = !p.corridors().iter().any(|c| c.alignment.eq_ignore_ascii_case(alignment));
    none.then(|| format!("'{alignment}' has no corridor yet."))
}

/// Start the composer on its Corridor tab with corridor `name` open,
/// detached. The plugin never waits for it: the composer is its own program
/// and outlives this command. Each call opens a window of its own, as
/// `RD_COMPOSER` does.
fn open_corridor_tab(host: &mut dyn HostApi, p: &Project, name: &str) -> Result<(), String> {
    open_corridor_at(host, p, name, None)
}

/// [`open_corridor_tab`] with the region at `station` selected (F1.5).
pub(super) fn open_corridor_at(host: &mut dyn HostApi, p: &Project, name: &str, station: Option<f64>) -> Result<(), String> {
    let program = editor_program();
    if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
        host.push_output(&corr_edit_not_opened_message(&program, &p.dir, name, station));
        return Ok(());
    }
    check_editor(&program)?;
    match corr_edit_command(&program, &p.dir, name, station).spawn() {
        Ok(mut child) => {
            // Reap it so it doesn't linger as a zombie of the plugin process.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            host.push_info(&format!("Civil-OCS: opened corridor '{name}' in the composer's Corridor tab."));
            Ok(())
        }
        Err(e) => Err(format!("Cannot start the subassembly composer ({}): {e}", program.display())),
    }
}

/// The command that opens corridor `name` of the project in `project`:
/// the composer's own command with the tab, the corridor and the project.
fn corr_edit_command(program: &std::path::Path, project: &std::path::Path, name: &str, station: Option<f64>) -> std::process::Command {
    let mut cmd = composer_command(program);
    cmd.arg("--tab").arg("corridor").arg("--corridor").arg(name);
    if let Some(s) = station {
        cmd.arg("--station").arg(format!("{s:.3}"));
    }
    cmd.arg("--project").arg(project);
    cmd
}

/// What a blocked launch prints instead of launching: the command it would
/// have run, in the order [`corr_edit_command`] gives its arguments.
fn corr_edit_not_opened_message(program: &std::path::Path, project: &std::path::Path, name: &str, station: Option<f64>) -> String {
    let at = station.map(|s| format!(" --station {s:.3}")).unwrap_or_default();
    format!(
        "  (not opened: CIVIL_NO_OPEN) {} --composer --tab corridor --corridor '{name}'{at} --project {}",
        program.display(),
        project.display()
    )
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{with_config, TestHost};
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

    fn submit(d: &mut CorrEditDialog, choice: usize) -> CommandStep {
        let values = [("corridor".to_string(), DialogValue::Choice { index: choice, text: String::new() })];
        d.on_dialog_response(DialogResponse::Submitted(values.into_iter().collect()))
    }

    /// The window is the composer's, on its Corridor tab, with the corridor
    /// and the project it is read from.
    #[test]
    fn corr_edit_command_opens_the_composer_on_the_corridor() {
        use std::ffi::OsStr;
        let program = std::path::Path::new("/cfg/plugins/civil-editor");
        let cmd = corr_edit_command(program, std::path::Path::new("/p/My Job"), "Main Road", None);
        assert_eq!(cmd.get_program(), OsStr::new("/cfg/plugins/civil-editor"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--composer", "--tab", "corridor", "--corridor", "Main Road", "--project", "/p/My Job"]);
        assert_eq!(
            corr_edit_not_opened_message(program, std::path::Path::new("/p/My Job"), "Main Road", None),
            "  (not opened: CIVIL_NO_OPEN) /cfg/plugins/civil-editor --composer --tab corridor --corridor 'Main Road' --project /p/My Job"
        );
        // F1.5: on the region at a station.
        let cmd = corr_edit_command(program, std::path::Path::new("/p/My Job"), "Main Road", Some(45.5));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--composer", "--tab", "corridor", "--corridor", "Main Road", "--station", "45.500", "--project", "/p/My Job"]);
    }

    /// The picker lists the project's corridors; Open dispatches the typed
    /// line (no pick after), Cancel just ends, and a name the line can't
    /// carry keeps the dialog open.
    #[test]
    fn corr_edit_dialog_dispatches_the_chosen_corridor() {
        let mut d = CorrEditDialog::new(vec!["Main Road".into(), "Ramp".into()]);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Edit Corridor", "Open"));
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { id, options, .. } if id == "corridor" => Some(options.clone()),
            _ => None,
        });
        assert_eq!(options, Some(vec!["Main Road".to_string(), "Ramp".into()]));
        match submit(&mut d, 1) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_CORREDIT Ramp"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none(), "answered: the host must not get the dialog again");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = CorrEditDialog::new(vec!["Main Road".into(), "Ramp".into()]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());

        let mut d = CorrEditDialog::new(vec![" Pad".into(), "Ramp".into()]);
        assert!(matches!(submit(&mut d, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "the dialog stays open");
        assert!(d.prompt().contains("Fix the values"));
    }

    /// None: says so. One: opens it. Several: the picker. Typed: that one,
    /// in any case, or the list of what there is.
    #[test]
    fn corr_edit_opens_one_asks_among_several_and_names_what_is_missing() {
        let p = crate::project::tests::temp_project("corredit");
        let mut host = TestHost::new();
        with_config(&p, || corr_edit(&mut host, ""));
        let e = host.errors.last().expect("no corridors is an error");
        assert_eq!(e, "Civil-OCS: Create a corridor first: Road Design › Corridors › Create Corridor.");
        assert_eq!(host.interactive, 0);

        // One corridor: bare opens it (the test build prints the launch).
        corridor(&p, "Main Road");
        let mut host = TestHost::new();
        with_config(&p, || corr_edit(&mut host, ""));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let line = host.infos.last().unwrap();
        assert!(line.contains("--composer --tab corridor --corridor 'Main Road' --project") && line.contains(&p.dir.display().to_string()), "{line}");
        assert_eq!(host.interactive, 0, "no dialog for the only corridor");

        // Several: the picker, and nothing opened yet.
        corridor(&p, "Ramp");
        let mut host = TestHost::new();
        with_config(&p, || corr_edit(&mut host, ""));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 1);
        assert!(host.infos.iter().all(|l| !l.contains("--composer")), "{:?}", host.infos);
        let def = host.started[0].modal_dialog().expect("the picker");
        assert_eq!(def.title, "Edit Corridor");

        // Typed, as the picker dispatches it; the stored spelling is passed on.
        let mut host = TestHost::new();
        with_config(&p, || corr_edit(&mut host, "ramp"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("--corridor 'Ramp'"), "{:?}", host.infos);
        assert_eq!(host.interactive, 0);
        assert!(host.undo.is_empty(), "the command edits nothing in the drawing");

        let mut host = TestHost::new();
        with_config(&p, || corr_edit(&mut host, "Nope"));
        let e = host.errors.last().unwrap();
        assert!(e.contains("No corridor named 'Nope'") && e.contains("Main Road, Ramp"), "{e}");
        let _ = std::fs::remove_dir_all(&p.dir);
    }
}
