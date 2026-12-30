// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_HYDROCALC [name]`: open the hydraulics calculator window
//! (`civil-editor --hydraulics`) on the project. A saved calculation's name
//! (`hydraulics/calcs/<name>.json`) opens it at once; a new name starts a
//! new calculation of that name.

use super::*;

use civil_engine::hydraulics::calc_out;

/// The window's arguments: the project, and the calculation to open when
/// one is named (a saved one by its real spelling, a new one as typed).
pub(super) fn hydro_args(project: &std::path::Path, args: &str) -> (Vec<std::ffi::OsString>, Option<String>) {
    let open = match args.trim() {
        "" => None,
        n => Some(calc_out::load_calc(project, n).map(|(real, _)| real).unwrap_or_else(|_| n.to_owned())),
    };
    let mut v: Vec<std::ffi::OsString> = vec!["--hydraulics".into(), "--project".into(), project.as_os_str().to_owned()];
    if let Some(o) = &open {
        v.push("--open".into());
        v.push(o.into());
    }
    (v, open)
}

/// `RD_HYDROCALC [name]`: open the hydraulics calculator on the project.
pub fn hydro_calc(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (argv, open) = hydro_args(&p.dir, args);
        let program = super::alignment::editor_program();
        let mut line = format!("{} --hydraulics --project {}", program.display(), p.dir.display());
        if let Some(o) = &open {
            line.push_str(&format!(" --open '{o}'"));
        }
        if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
            host.push_output(&format!("  (not opened: CIVIL_NO_OPEN) {line}"));
            return Ok(());
        }
        super::alignment::check_editor(&program)?;
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&argv);
        for var in super::alignment::APPIMAGE_ENV {
            cmd.env_remove(var);
        }
        super::alignment::detach(&mut cmd);
        match cmd.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                host.push_info("Civil-OCS: opened the hydraulics calculator.");
                Ok(())
            }
            Err(e) => Err(format!("Cannot start the hydraulics calculator ({}): {e}", program.display())),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
    use super::*;
    use civil_engine::hydraulics::calc::Calc;
    use std::ffi::OsString;

    fn run(p: &Project, host: &mut TestHost, args: &str) {
        with_config(p, || hydro_calc(host, args));
    }

    #[test]
    fn launch_args_name_the_project_and_the_calculation() {
        let p = hunt_project("hydro-launch", 100.0, false, 10.0);
        let (argv, open) = hydro_args(&p.dir, "");
        assert_eq!(argv, vec![OsString::from("--hydraulics"), "--project".into(), p.dir.as_os_str().to_owned()]);
        assert_eq!(open, None);
        // A saved name opens with its real spelling; a new one as typed.
        calc_out::save_calc(&p.dir, "Ditch A", &Calc::default()).unwrap();
        let (argv, open) = hydro_args(&p.dir, " ditch_a ");
        assert_eq!(open.as_deref(), Some("Ditch A"));
        assert_eq!(&argv[3..], [OsString::from("--open"), "Ditch A".into()]);
        assert_eq!(hydro_args(&p.dir, "Brand new").1.as_deref(), Some("Brand new"));

        let mut host = TestHost::new();
        run(&p, &mut host, "ditch_a");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let out = host.infos.join("\n");
        assert!(out.contains("--hydraulics --project") && out.contains("--open 'Ditch A'"), "{out}");
        let mut host = TestHost::new();
        run(&p, &mut host, "");
        let out = host.infos.join("\n");
        assert!(out.contains("--hydraulics --project") && !out.contains("--open"), "{out}");
    }
}
