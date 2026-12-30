// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_SURFDELETE`: remove a surface from the project through its version
//! history.

use super::batch_delete::{self, Kind};
use super::*;

/// `RD_SURFDELETE <name>`: remove a surface from the project through its
/// version history. Its file and labels move to `surface/deleted/`, and a
/// version-history watcher erases its drawing, with no command. Refused
/// while a corridor targets it, a grading is graded to it, a volume surface
/// is built from it, a surface profile is sampled from it, a polyline
/// section samples it, or it is a grading's own surface.
///
/// `NAMES=a,b` and `MATCH=EG*` delete several in one history save (a name's
/// spaces are written `_`, a comma `%2C`); an unknown name, or a blocker on
/// any of them, refuses them all. Bare, a tick list (see
/// [`batch_delete::BatchDeleteDialog`]) asks once more and dispatches the
/// `NAMES=` form. With no surfaces it says so.
pub fn surf_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return batch_delete::open_dialog(host, Kind::Surface, &p);
        }
        if batch_delete::run_typed(host, Kind::Surface, &p, args)? {
            return Ok(());
        }
        let data = p.surface(args.trim())?;
        let name = data.name;
        let deps = p.core().surface_dependents(&name);
        if deps.is_blocked() {
            let blockers = deps.blockers();
            return Err(format!(
                "Surface '{name}' is used by {}; change those first.{}",
                blockers.join(", "),
                polyline_section_remove_hint(&blockers)
            ));
        }
        let recorded = civil_engine::history::apply_surface_delete(&p.core(), &name, "RD_SURFDELETE")?;
        host.push_info(&format!(
            "Civil-OCS: deleted surface '{}' (kept in {}).",
            recorded.applied.name,
            recorded.applied.bin.display()
        ));
        for view in deps.affected() {
            host.push_output(&say_the_buttons(&format!("  {view} keeps its drawn lines until RD_SECTIONVIEWS redraws it.")));
        }
        Ok(())
    });
}
