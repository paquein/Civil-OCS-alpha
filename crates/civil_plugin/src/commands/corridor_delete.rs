// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRDELETE`: remove a corridor from the project through its version
//! history.

use super::batch_delete::{self, Kind};
use super::*;

/// `RD_CORRDELETE <name>`: remove a corridor from the project through its
/// version history. Its file moves to `corridor/deleted/`, and a
/// version-history watcher erases its drawing, with no command. Refused
/// while a corridor surface is built from it.
///
/// `NAMES=a,b` and `MATCH=C*` delete several in one history save (a name's
/// spaces are written `_`, a comma `%2C`); an unknown name, or a blocker on
/// any of them, refuses them all. Bare, a tick list (see
/// [`batch_delete::BatchDeleteDialog`]) asks once more and dispatches the
/// `NAMES=` form. With no corridors it says so.
pub fn corr_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return batch_delete::open_dialog(host, Kind::Corridor, &p);
        }
        if batch_delete::run_typed(host, Kind::Corridor, &p, args)? {
            return Ok(());
        }
        let typed = args.trim();
        let mut corridors = p.corridors();
        let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
        let i = find_named(&names, typed).ok_or_else(|| {
            format!(
                "No corridor named '{typed}' (corridors: {}).{}",
                if names.is_empty() { "none".to_string() } else { names.join(", ") },
                civil_engine::project::unreadable_note("corridor", &p.damaged_corridor_files())
            )
        })?;
        let name = corridors.swap_remove(i).name;
        let deps = p.core().corridor_dependents(&name);
        if deps.is_blocked() {
            return Err(format!("Corridor '{name}' is used by {}; change those first.", deps.blockers().join(", ")));
        }
        let recorded = civil_engine::history::apply_corridor_delete(&p.core(), &name, "RD_CORRDELETE")?;
        host.push_info(&format!(
            "Civil-OCS: deleted corridor '{}' (kept in {}).",
            recorded.applied.name,
            recorded.applied.bin.display()
        ));
        for view in deps.affected() {
            host.push_output(&say_the_buttons(&format!("  {view} keeps its drawn top until RD_SECTIONVIEWS redraws it.")));
        }
        Ok(())
    });
}
