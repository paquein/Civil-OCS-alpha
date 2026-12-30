//! `RD_CORRREGION`: a corridor's regions edited by typed line (F1.2, user
//! 2026-11-19: "doing corridors should be a super easy and dynamic
//! workflow"). These are the lines the Add / Split dialogs, the station
//! picks and the boundary grips dispatch: each edit is a version-history
//! save, then the corridor is rebuilt and redrawn in one undo step (only
//! marked when auto rebuild is paused or the corridor's own setting is off).

use super::*;
use civil_engine::format::format_station;
use civil_engine::corridor::Region;
use civil_engine::corridor_region_edit::{self as edit, AddOver};
use civil_engine::update;

const ACTIONS: [&str; 5] = ["ADD", "SPLIT", "MOVE", "DELETE", "LIST"];

/// What a typed line asks for.
#[derive(Debug, Clone, PartialEq)]
enum Action {
    Add { from: f64, to: f64, assembly: Option<String>, freq: Option<f64> },
    Split { at: f64 },
    Move { at: f64, to: f64 },
    Delete { n: usize },
    List,
}

/// (the action, the corridor named, or empty, and `OPEN=yes`: open the
/// composer on the new region after an ADD or SPLIT, F1.5).
fn parse_args_open(args: &str) -> Result<(Action, String, bool), String> {
    let mut open = false;
    let mut kept: Vec<&str> = Vec::new();
    for w in args.split_whitespace() {
        match w.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("OPEN") => open = civil_engine::update::parse_on_off(v).map_err(|_| format!("OPEN={v}: yes or no"))?,
            _ => kept.push(w),
        }
    }
    let (action, name) = parse_args(&kept.join(" "))?;
    if open && !matches!(action, Action::Add { .. } | Action::Split { .. }) {
        return Err("OPEN= goes with ADD or SPLIT".into());
    }
    Ok((action, name, open))
}

/// (the action, the corridor named, or empty).
fn parse_args(args: &str) -> Result<(Action, String), String> {
    let (opts, _, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let verb = match words.iter().rposition(|w| ACTIONS.iter().any(|a| a.eq_ignore_ascii_case(w))) {
        Some(i) => words.remove(i).to_ascii_uppercase(),
        None => "LIST".to_owned(),
    };
    let name = words.join(" ");
    let allowed: &[&str] = match verb.as_str() {
        "ADD" => &["FROM", "TO", "ASSEMBLY", "FREQ"],
        "SPLIT" => &["AT"],
        "MOVE" => &["AT", "TO"],
        "DELETE" => &["N"],
        _ => &[],
    };
    if let Some((k, _)) = opts.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
        return Err(if allowed.is_empty() { format!("{verb} takes no options ({k}= given)") } else { format!("{verb} takes {} (not {k}=)", allowed.iter().map(|a| format!("{a}=")).collect::<Vec<_>>().join(", ")) });
    }
    let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.as_str());
    let station = |k: &str| -> Result<f64, String> {
        let v = get(k).ok_or_else(|| format!("{verb} needs {k}=<station>"))?;
        parse_station(v).map_err(|e| format!("{k}={v}: {e}"))
    };
    let action = match verb.as_str() {
        "ADD" => Action::Add {
            from: station("FROM")?,
            to: station("TO")?,
            assembly: get("ASSEMBLY").map(|v| v.replace('_', " ")).filter(|v| !v.trim().is_empty()),
            freq: get("FREQ").map(|v| super::corridor::corridor_freq(v)).transpose()?,
        },
        "SPLIT" => Action::Split { at: station("AT")? },
        "MOVE" => Action::Move { at: station("AT")?, to: station("TO")? },
        "DELETE" => {
            let v = get("N").ok_or("DELETE needs N=<region number> (RD_CORRREGION LIST numbers them)")?;
            Action::Delete { n: v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| format!("N={v}: a region number from 1"))? }
        }
        _ => Action::List,
    };
    Ok((action, name))
}

/// `R2 0+120.00 → 0+340.00 · Basic Road · every 10 m`.
fn region_line(n: usize, r: &Region, freq: f64) -> String {
    let every = r.frequency.unwrap_or(freq);
    format!("R{n} {} → {} · {} · every {every} m{}", format_station(r.start, 2), format_station(r.end, 2), r.assembly, if r.overrides.is_empty() { String::new() } else { format!(" · {}", plural(r.overrides.len(), "override")) })
}

/// The boundary at displayed station `at`: `(region, true)` for that
/// region's end, `(region, false)` for its start (only where no region ends
/// there: the corridor's start or after a gap).
pub(super) fn boundary_at(regions: &[Region], a: &Alignment, at: f64) -> Option<(usize, bool)> {
    let near = |s: f64| (a.station_to_internal(s) - a.station_to_internal(at)).abs() < 0.006;
    regions.iter().position(|r| near(r.end)).map(|k| (k, true)).or_else(|| regions.iter().position(|r| near(r.start)).map(|k| (k, false)))
}

/// `RD_CORRREGION [<corridor>] ADD FROM= TO= [ASSEMBLY=] [FREQ=] | SPLIT AT=
/// | MOVE AT= TO= | DELETE N= | LIST`.
pub fn corr_region(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (action, name, open_after) = parse_args_open(args)?;
        let corridors = p.corridors();
        let c = match (name.is_empty(), corridors.len()) {
            (_, 0) => return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name)),
            (true, 1) => corridors[0].clone(),
            (true, _) => return Err(format!("Name the corridor (corridors: {}).", corridors.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
            (false, _) => {
                let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
                let i = find_named(&names, &name).ok_or_else(|| format!("No corridor named '{name}' (corridors: {}).", names.join(", ")))?;
                corridors[i].clone()
            }
        };
        let a = Alignment::new(&p.alignment(&c.alignment)?).map_err(|e| e.to_string())?;
        let mut regions = c.effective_regions(&a);
        let what = match &action {
            Action::List => {
                host.push_info(&format!("Civil-OCS: corridor '{}' has {} on '{}':", c.name, plural(regions.len(), "region"), c.alignment));
                for (k, r) in regions.iter().enumerate() {
                    host.push_output(&format!("  {}", region_line(k + 1, r, c.frequency)));
                }
                for (s, e) in edit::gaps(&regions, &a) {
                    host.push_output(&format!("  (no region {} → {})", format_station(s, 2), format_station(e, 2)));
                }
                return Ok(());
            }
            Action::Add { from, to, assembly, freq } => {
                let mut from_library = false;
                let assembly = match assembly {
                    Some(name) => {
                        let (found, lib) = super::corridor::corridor_assembly_or_library(&p, name, &super::corridor::library_folder())?;
                        from_library = lib;
                        Some(found)
                    }
                    None => None,
                };
                let AddOver { index, covered, trimmed, split, stretched, .. } = edit::add_over(&mut regions, &a, *from, *to, assembly.as_deref(), c.frequency, &c.assembly).map_err(|e| e.to_string())?;
                if let Some(f) = freq {
                    let r = &regions[index];
                    let len = a.station_to_internal(r.end) - a.station_to_internal(r.start);
                    if len <= *f + 1e-9 {
                        return Err(format!("FREQ={f}: the region is {len:.2} m, so it needs a step shorter than that"));
                    }
                    regions[index].frequency = Some(*f);
                }
                if from_library {
                    let (copied, lines) = p.core().copy_library_assembly(&super::corridor::library_folder(), &regions[index].assembly).map_err(|e| e.to_string())?;
                    regions[index].assembly = copied;
                    for l in lines {
                        host.push_output(&format!("  {}", super::corridor::capitalized(&l)));
                    }
                }
                let mut s = format!("added {}", region_line(index + 1, &regions[index], c.frequency));
                if split {
                    s.push_str("; the region it landed in now stands on both sides");
                }
                if covered > 0 {
                    s.push_str(&format!("; replaced {covered_region}", covered_region = plural(covered, "region")));
                }
                if trimmed > 0 {
                    s.push_str(&format!("; shortened {trimmed}"));
                }
                // Past the corridor's end (or before its start): no gap.
                if let Some(st) = stretched {
                    s.push_str(&format!("; {} (no gap is left)", st.text()));
                }
                s
            }
            Action::Split { at } => {
                let k = edit::split_at(&mut regions, &a, *at).map_err(|e| e.to_string())?;
                format!("split at {}: R{} and R{}", format_station(*at, 2), k, k + 1)
            }
            Action::Move { at, to } => {
                let (k, end) = boundary_at(&regions, &a, *at).ok_or_else(|| {
                    format!("No region starts or ends at {} (RD_CORRREGION {} LIST shows the boundaries)", format_station(*at, 2), c.name)
                })?;
                if end {
                    edit::move_end(&mut regions, &a, k, *to).map_err(|e| e.to_string())?;
                } else {
                    edit::move_start(&mut regions, &a, k, *to).map_err(|e| e.to_string())?;
                }
                format!("moved the boundary at {} to {}", format_station(*at, 2), format_station(*to, 2))
            }
            Action::Delete { n } => {
                if *n > regions.len() {
                    return Err(format!("Corridor '{}' has {}; N={n} names none", c.name, plural(regions.len(), "region")));
                }
                let gone = regions[n - 1].clone();
                let heir = edit::delete_region(&mut regions, n - 1).map_err(|e| e.to_string())?;
                format!("deleted R{n} ({} → {}, {}); R{} took its stretch", format_station(gone.start, 2), format_station(gone.end, 2), gone.assembly, heir + 1)
            }
        };
        // The new region, for OPEN=yes: the middle of the added one, or of
        // the split's second half.
        let open_at = match &action {
            Action::Add { from, to, .. } => Some((from + to) / 2.0),
            Action::Split { at } => regions.iter().find(|r| (r.start - at).abs() < 0.006).map(|r| (r.start + r.end) / 2.0),
            _ => None,
        }
        .filter(|_| open_after);
        let stored = p.core().corridor_stored(&c.name)?;
        // The undo list says what was done to which corridor (D2).
        let undo = undo_label(if matches!(action, Action::Move { .. }) { "Move region boundary" } else { "Edit corridor regions" }, &c.name);
        civil_engine::history::apply_corridor_regions(&p.core(), &stored, regions, "RD_CORRREGION")?;
        if let Some(s) = open_at {
            // A window, not a dialog: it may follow the picks (A7).
            if let Err(e) = super::corridor_edit::open_corridor_at(host, &p, &c.name, Some(s)) {
                host.push_output(&format!("  The composer did not open: {e}"));
            }
        }
        host.push_info(&say_the_buttons(&format!("Civil-OCS: corridor '{}': {what}. Saved (RD_RESTORE LAST takes it back).", c.name)));
        if !update::corridor_rebuilds(&p.dir, &c.name) {
            let why = if update::auto_rebuild_on(&p.dir) { "its own rebuild after save is off" } else { "auto rebuild is paused" };
            host.push_output(&say_the_buttons(&format!("  Not rebuilt: {why}; RD_REBUILD rebuilds it.")));
            // F2.3: its OUT OF DATE mark, in this edit's undo step (none
            // when the mark is already there or the corridor isn't drawn).
            crate::stale_cue::sync_undo(host, &p, Some(&undo));
            return Ok(());
        }
        let fresh = p.corridors().into_iter().find(|x| x.name.eq_ignore_ascii_case(&c.name)).ok_or("The corridor was saved but can't be read back")?;
        host.push_undo(&undo);
        let mut sum = update::Summary::default();
        super::rebuild::rebuild_corridors_into(host, &p, &[fresh], &mut sum);
        host.bump_geometry();
        host.set_dirty();
        super::rebuild::push_summary(host, &sum);
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_parses_the_action_anywhere_and_the_name_with_spaces() {
        assert_eq!(parse_args("Main Road ADD FROM=0+020 TO=60 ASSEMBLY=Basic_Road").unwrap(), (Action::Add { from: 20.0, to: 60.0, assembly: Some("Basic Road".into()), freq: None }, "Main Road".into()));
        assert_eq!(parse_args("split AT=50 Main Road").unwrap(), (Action::Split { at: 50.0 }, "Main Road".into()));
        assert_eq!(parse_args("MOVE AT=40 TO=45").unwrap(), (Action::Move { at: 40.0, to: 45.0 }, String::new()));
        assert_eq!(parse_args("Main Road").unwrap(), (Action::List, "Main Road".into()));
        assert_eq!(parse_args("DELETE N=2").unwrap().0, Action::Delete { n: 2 });
        assert_eq!(parse_args_open("Main Road SPLIT AT=50 OPEN=yes").unwrap(), (Action::Split { at: 50.0 }, "Main Road".into(), true));
        assert!(!parse_args_open("ADD FROM=1 TO=9").unwrap().2);
        assert!(parse_args_open("LIST OPEN=yes").unwrap_err().contains("ADD or SPLIT"));
        for (line, why) in [
            ("ADD FROM=1", "TO="),
            ("ADD FROM=1 TO=x", "not a station"),
            ("SPLIT TO=3", "SPLIT takes AT="),
            ("DELETE N=0", "from 1"),
            ("ADD FROM=0 TO=50 FREQ=-1", "positive"),
            ("LIST AT=3", "no options"),
        ] {
            let e = parse_args(line).unwrap_err();
            assert!(e.contains(why), "{line}: {e}");
        }
    }
}
