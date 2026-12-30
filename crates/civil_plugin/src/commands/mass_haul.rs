// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_MASSHAUL`: the mass haul view and report (Civil 3D's Mass Haul
//! Diagram), from the earthwork volumes of RD_VOLUMES.

use super::sections::{volume_calc, VolumeRun};
use super::*;
use crate::masshaul::{self, MassHaulView, MASS_LAYERS, TAG_KIND};
use civil_engine::masshaul::MassHaul;

/// The options RD_MASSHAUL takes besides the alignment.
const KEYS: &str = "GROUP, CORRIDOR, SURF, SWELL, SHRINK, FREEHAUL, AT, NAME";

/// The mass haul of a volume run: its rows at their internal stations.
pub(super) fn mass_of(run: &VolumeRun, swell: f64, shrink: f64, freehaul: Option<f64>) -> Result<MassHaul, String> {
    let rows: Vec<(f64, f64, f64)> = run.internal.iter().zip(&run.rows).map(|(&s, r)| (s, r.cut, r.fill)).collect();
    civil_engine::masshaul::mass_haul(&rows, swell, shrink, freehaul)
}

fn tag(name: &str) -> Tag {
    Tag::bare(TAG_KIND, name)
}

/// The view's volumes, mass haul and entities, computed afresh from the
/// project as it is now.
pub(super) fn build(p: &Project, v: &MassHaulView) -> Result<(Alignment, VolumeRun, MassHaul, Vec<EntityType>), String> {
    let data = p.alignment(&v.alignment)?;
    let a = Alignment::new(&data).map_err(|e| e.to_string())?;
    let opts = vec![("GROUP".to_string(), v.group.clone()), ("CORRIDOR".to_string(), v.corridor.clone()), ("SURF".to_string(), v.surface.clone())];
    let run = volume_calc(p, &a, v.alignment.clone(), opts, None)?;
    let m = mass_of(&run, v.swell, v.shrink, v.freehaul)?;
    let set = p.label_set_for(&v.alignment);
    let layout = masshaul::Layout { text_height: set.text_height, station_format: set.station_format, hgrid: set.major_station };
    let title = format!("Mass haul {}: {} ({} vs {}), swell {}, shrink {}", v.name, run.corridor, run.group, run.surface, v.swell, v.shrink);
    let ents = masshaul::entities(&a, &m, v.at, &title, &layout);
    Ok((a, run, m, ents))
}

/// A recorded view's entities, computed afresh, or why not.
pub fn recorded_mass_haul_entities(p: &Project, v: &MassHaulView) -> Result<Vec<EntityType>, String> {
    build(p, v).map(|(_, _, _, e)| e)
}

/// Redraw the recorded mass haul views drawn here that `pick` selects, in
/// the caller's undo step. An undrawn record stays undrawn. Returns how
/// many were redrawn and a line per view that could not be (it keeps what
/// is drawn).
pub(super) fn redraw_mass_hauls(host: &mut dyn HostApi, p: &Project, pick: impl Fn(&MassHaulView) -> bool) -> (Vec<String>, Vec<String>) {
    let views: Vec<_> = p.mass_hauls().into_iter().filter(|v| pick(v)).collect();
    if views.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let drawn = draw::drawn_names(host, &MASS_LAYERS, TAG_KIND);
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for v in views {
        if !drawn.iter().any(|d| d.eq_ignore_ascii_case(&v.name)) {
            continue;
        }
        match recorded_mass_haul_entities(p, &v) {
            Ok(ents) => {
                draw::erase_tagged(host, &MASS_LAYERS, &tag(&v.name));
                draw::add_tagged(host, ents, &tag(&v.name));
                done.push(v.name);
            }
            Err(e) => failed.push(format!("mass haul view '{}' ({e})", v.name)),
        }
    }
    (done, failed)
}

/// [`redraw_mass_hauls`] recorded in a summary.
pub(super) fn redraw_mass_hauls_into(host: &mut dyn HostApi, p: &Project, pick: impl Fn(&MassHaulView) -> bool, sum: &mut civil_engine::update::Summary) {
    use civil_engine::update::Kind;
    let (done, failed) = redraw_mass_hauls(host, p, pick);
    for n in done {
        sum.updated(Kind::MassHaul, n);
    }
    for f in failed {
        sum.failed(Kind::MassHaul, f, "not updated");
    }
}

/// The next free `<alignment> - MH <n>`.
fn default_name(p: &Project, alignment: &str) -> String {
    let taken: Vec<String> = p.mass_hauls().into_iter().map(|v| v.name.to_lowercase()).collect();
    (1..).map(|n| format!("{alignment} - MH {n}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap()
}

fn positive(k: &str, v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a positive number"))
}

/// `RD_MASSHAUL [alignment] [GROUP=] [CORRIDOR=] [SURF=] [SWELL=1]
/// [SHRINK=1] [FREEHAUL=<m>] [AT=x,y] [NAME=<view>]`, and `RD_MASSHAUL
/// NAME=<view> DELETE`. Draws the mass haul view with its lower-left corner
/// at AT (picked when not given, unless NAME is a recorded view: then it
/// stays where it is), records it in `masshauls.json`, and writes
/// `reports/<view>_MassHaul.csv`. A recorded NAME takes its recorded
/// values for whatever is not typed. Bare, it opens the RD_VOLUMES dialog
/// with the mass haul fields.
pub fn mass_haul(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = super::sections::mass_haul_dialog(&p);
            let d = d.ok_or_else(|| super::sections::no_volumes_yet(&p))?;
            host.start_interactive(crate::commands::polished(d));
            return Ok(());
        }
        let (mut opts, hex, rest) = split_args(args);
        let take = |opts: &mut Vec<(String, String)>, k: &str| opts.iter().position(|(o, _)| o == k).map(|i| opts.remove(i).1);
        let name = take(&mut opts, "NAME").map(|n| spaced_name(&n)).transpose()?;
        let at = take(&mut opts, "AT");
        let swell = take(&mut opts, "SWELL");
        let shrink = take(&mut opts, "SHRINK");
        let freehaul = take(&mut opts, "FREEHAUL");
        if let Some((k, _)) = opts.iter().find(|(k, _)| !matches!(k.as_str(), "GROUP" | "CORRIDOR" | "SURF")) {
            return Err(format!("Unknown option '{k}' ({KEYS})"));
        }
        let record = name.as_ref().and_then(|n| p.mass_hauls().into_iter().find(|v| v.name.eq_ignore_ascii_case(n)));
        // DELETE: the last word, with NAME=.
        let (rest, delete) = split_flag(&rest, "DELETE", p.alignments().iter().filter_map(|d| d.name.as_deref()));
        if delete {
            let n = name.ok_or("DELETE needs the view's NAME=")?;
            host.push_undo(&undo_cmd("RD_MASSHAUL"));
            let erased = draw::erase_tagged(host, &MASS_LAYERS, &tag(&n));
            let had = p.delete_mass_haul(&n)?;
            if !had && erased == 0 {
                return Err(format!("No mass haul view '{n}'"));
            }
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: mass haul view '{n}' deleted ({erased_entities}).", erased_entities = plural(erased, "entity")));
            return Ok(());
        }
        let alignment = match (hex, rest.is_empty(), &record) {
            (Some(h), _, _) => picked_alignment(host, &h)?,
            (None, false, _) => rest,
            (None, true, Some(r)) => r.alignment.clone(),
            (None, true, None) => {
                // Alignment and corner in one interactive, as RD_PROFILEVIEW.
                let mut all = opts.clone();
                for (k, v) in [("NAME", name.as_ref().map(|n| n.replace(' ', "_"))), ("SWELL", swell), ("SHRINK", shrink), ("FREEHAUL", freehaul), ("AT", at.clone())] {
                    if let Some(v) = v {
                        all.push((k.into(), v));
                    }
                }
                PickAlignmentThenPoint::new("RD_MASSHAUL", opts_text(&all), "Pick the lower-left corner of the mass haul view:", at.is_some()).start(host);
                return Ok(());
            }
        };
        let data = p.alignment(&alignment)?;
        let alignment = data.name.clone().unwrap_or(alignment);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        // A recorded view on this alignment fills what is not typed.
        let record = record.filter(|r| r.alignment.eq_ignore_ascii_case(&alignment));
        let mut vol_opts = opts.clone();
        if let Some(r) = &record {
            for (k, v) in [("GROUP", &r.group), ("CORRIDOR", &r.corridor), ("SURF", &r.surface)] {
                if !vol_opts.iter().any(|(o, _)| o == k) {
                    vol_opts.push((k.into(), v.clone()));
                }
            }
        }
        let swell = match swell {
            Some(v) => positive("SWELL", &v)?,
            None => record.as_ref().map_or(1.0, |r| r.swell),
        };
        let shrink = match shrink {
            Some(v) => positive("SHRINK", &v)?,
            None => record.as_ref().map_or(1.0, |r| r.shrink),
        };
        let freehaul = match freehaul.as_deref() {
            Some("-") | Some("") => None,
            Some(v) if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("off") => None,
            Some(v) => Some(v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("FREEHAUL={v}: needs metres, 0 or more (or - for none)"))?),
            None => record.as_ref().and_then(|r| r.freehaul),
        };
        // Refuse before any pick.
        let run = volume_calc(&p, &a, alignment.clone(), vol_opts, None)?;
        mass_of(&run, swell, shrink, freehaul)?;
        let origin = match (&at, &record) {
            (Some(at), _) => {
                // Both spellings: AT=x,y typed, AT=x:y from a pick.
                at_xy(&at)?
            }
            (None, Some(r)) => r.at,
            (None, None) => {
                host.start_interactive(crate::commands::polished(Box::new(PickCorner { args: args.to_owned() })));
                return Ok(());
            }
        };
        let name = name.unwrap_or_else(|| default_name(&p, &alignment));
        let view = MassHaulView {
            name: name.clone(),
            alignment: alignment.clone(),
            group: run.group.clone(),
            corridor: run.corridor.clone(),
            surface: run.surface.clone(),
            swell,
            shrink,
            freehaul,
            at: origin,
        };
        let (a, run, m, ents) = build(&p, &view)?;
        host.push_undo(&undo_cmd("RD_MASSHAUL"));
        draw::ensure_layers(host);
        let erased = draw::erase_tagged(host, &MASS_LAYERS, &tag(&name));
        let n = draw::add_tagged(host, ents, &tag(&name));
        host.bump_geometry();
        host.set_dirty();
        let mut notes = Vec::new();
        if let Err(e) = p.save_mass_haul(&view) {
            notes.push(format!("It is not recorded, so it will not follow volume changes: {e}."));
        }
        let dir = p.dir.join("reports");
        let path = dir.join(format!("{}_MassHaul.csv", project::file_stem(&name)));
        let csv = masshaul::csv(&a, &m);
        match std::fs::create_dir_all(&dir).and_then(|_| civil_engine::history::write(&path, &csv)) {
            Ok(()) => {
                notes.push(format!("Report in {}.", path.display()));
                if let Ok(h) = crate::rptout::html_beside(&path, &csv, &format!("Mass Haul — {name}"), &p.name) {
                    host.push_output(&format!("  HTML: {}", h.display()));
                }
            }
            Err(e) => notes.push(format!("The report could not be written to {}: {e}.", path.display())),
        }
        for l in masshaul::summary_lines(&a, &m) {
            host.push_output(&l);
        }
        let mut msg = format!(
            "Civil-OCS: mass haul view '{name}' of '{}' against '{}' ({} sections, swell {swell}, shrink {shrink}{}): {n_entities}{}.",
            run.corridor,
            run.surface,
            run.rows.len(),
            freehaul.map(|f| format!(", free haul {f} m")).unwrap_or_default(),
            if erased > 0 { format!(", replacing the {erased} drawn before") } else { String::new() }, n_entities = plural(n, "entity")
        );
        for w in notes.iter().chain(&run.warnings) {
            msg.push(' ');
            msg.push_str(w);
        }
        host.push_info(&msg);
        next_in_job(host, "RD_MASSHAUL");
        Ok(())
    });
}

/// Pick the lower-left corner, then dispatch the typed form with `AT=`.
struct PickCorner {
    args: String,
}

impl InteractiveCommand for PickCorner {
    fn prompt(&self) -> String {
        "RD_MASSHAUL  Pick the lower-left corner of the mass haul view:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, false)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_MASSHAUL {} {}", at_token(pt), self.args))
    }
}
