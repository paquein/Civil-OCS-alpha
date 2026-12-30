// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_UTILDESIGN [alignment] [NET=<network>]`: open the utilities designer
//! (`civil-editor --utilities`, U4) on the project's pipe networks. The
//! alignment is the one its profile and sections follow (a bare call: the
//! window takes the first network's alignment, else the project's first);
//! `NET=` selects that network at once. Names take `_` for a space.
//!
//! The window saves the networks as a version-history save; the panels'
//! watcher then redraws them here ([`crate::utility_watch`]).

use super::*;

use civil_engine::hydraulics::pipenet;

/// The window's arguments, the alignment and the network (real names),
/// from the command's `args`.
pub(super) fn util_args(project: &Project, args: &str) -> Result<(Vec<std::ffi::OsString>, Option<String>, Option<String>), String> {
    let mut align: Option<String> = None;
    let mut net: Option<String> = None;
    let mut words: Vec<&str> = Vec::new();
    for w in args.split_whitespace() {
        match w.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("NET") => {
                let n = v.trim().replace('_', " ");
                let real = pipenet::find_network(&project.dir, &n).ok_or_else(|| {
                    let names = pipenet::network_names(&project.dir);
                    format!("No pipe network '{n}' ({})", if names.is_empty() { "the project has none yet: RD_PIPENET makes them".into() } else { names.join(", ") })
                })?;
                net = Some(real);
            }
            Some((k, _)) => return Err(format!("Unknown option '{k}=' (RD_UTILDESIGN [alignment] [NET=<network>])")),
            None => words.push(w),
        }
    }
    if pipenet::network_names(&project.dir).is_empty() {
        return Err("The project has no pipe networks yet: RD_PIPENET makes them".into());
    }
    if !words.is_empty() {
        let a = words.join(" ").replace('_', " ");
        let data = project.alignment_stored(&a).map_err(|e| e.to_string())?;
        align = Some(data.name.unwrap_or(a));
    }
    let mut v: Vec<std::ffi::OsString> = vec!["--utilities".into(), "--project".into(), project.dir.as_os_str().to_owned()];
    if let Some(a) = &align {
        v.push("--align".into());
        v.push(a.into());
    }
    if let Some(n) = &net {
        v.push("--net".into());
        v.push(n.into());
    }
    Ok((v, align, net))
}

/// `RD_UTILDESIGN [alignment] [NET=<network>]`.
pub fn util_design(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (argv, align, net) = util_args(&p, args)?;
        let program = super::alignment::editor_program();
        let mut line = format!("{} --utilities --project {}", program.display(), p.dir.display());
        if let Some(a) = &align {
            line.push_str(&format!(" --align '{a}'"));
        }
        if let Some(n) = &net {
            line.push_str(&format!(" --net '{n}'"));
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
                host.push_info("Civil-OCS: opened the utilities designer; its saves are redrawn here.");
                Ok(())
            }
            Err(e) => Err(format!("Cannot start the utilities designer ({}): {e}", program.display())),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{with_config, TestHost};
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn launch_args_name_the_project_the_alignment_and_the_network() {
        let p = crate::project::tests::temp_project("utildesign-launch");
        assert!(util_args(&p, "").unwrap_err().contains("no pipe networks"));
        civil_engine::test_support::utility_project(&p.dir);
        let (argv, a, n) = util_args(&p, "").unwrap();
        assert_eq!(argv, vec![OsString::from("--utilities"), "--project".into(), p.dir.as_os_str().to_owned()]);
        assert_eq!((a, n), (None, None));
        // Real spellings; `_` for a space; NET= case ignored.
        let (argv, a, n) = util_args(&p, "main net=storm").unwrap();
        assert_eq!((a.as_deref(), n.as_deref()), (Some("Main"), Some("Storm")));
        assert_eq!(&argv[3..], [OsString::from("--align"), "Main".into(), "--net".into(), "Storm".into()]);
        assert!(util_args(&p, "Nope").is_err());
        assert!(util_args(&p, "NET=Nope").unwrap_err().contains("No pipe network 'Nope'"));
        assert!(util_args(&p, "FOO=1").unwrap_err().contains("Unknown option"));

        let mut host = TestHost::new();
        with_config(&p, || util_design(&mut host, "Main NET=Water"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let out = host.infos.join("\n");
        assert!(out.contains("--utilities --project") && out.contains("--align 'Main'") && out.contains("--net 'Water'"), "{out}");
    }
}
