// SPDX-License-Identifier: GPL-3.0-or-later
//! Redraw the pipe networks an outside save wrote (U4).
//!
//! The Utilities window (`civil-editor --utilities`, `RD_UTILDESIGN`) saves
//! its networks as one version-history save naming them
//! (`civil_engine::history::apply_networks`). The history watcher
//! ([`crate::history_watch`]) sees the save and, while a drawing of the
//! project is bound, calls [`run`] before redrawing the profile views the
//! save names (`view_alignments`, which show the pipes, their ellipses and
//! the conflict markers). In one undo group, and only for what is drawn in
//! this drawing:
//!
//! - each saved network's plan and 3D polylines (tag `PIPENET <name>`) are
//!   replaced by its drawing from the project, as `RD_PIPEDRAW` draws them;
//! - the saved interference check (`conflicts.json`), when there is one, is
//!   run again with its own options and saved, and its plan and 3D markers
//!   are replaced;
//! - the section views drawn here are redrawn (their pipe cuts and
//!   conflict marks come from the project).
//!
//! A network or view not drawn here stays undrawn; nothing drawn means no
//! undo step.

use std::sync::Arc;

use civil_engine::hydraulics::interference as itf;
use civil_engine::hydraulics::pipenet;
use ocs_plugin_api::host::PluginRequestSender;
use ocs_plugin_api::ipc::protocol::PluginRequest;

use crate::corridor_watch::tagged;
use crate::draw::Tag;
use crate::history_watch::{add_layers, add_tagged, remove_entities, request};
use crate::project::Project;

/// What a run did.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    /// Networks whose plan and 3D drawing were replaced here.
    pub(crate) drawn: Vec<String>,
    /// The saved conflict check ran again (its finding count).
    pub(crate) conflicts: Option<usize>,
    /// Whether its markers were replaced here.
    pub(crate) markers: bool,
    pub(crate) section_views: usize,
    /// Per-object failures, as command-line lines.
    pub(crate) lines: Vec<String>,
}

/// Redraw `networks` (saved by an outside program) where they are drawn.
pub(crate) fn run(sender: &Arc<dyn PluginRequestSender>, project: &Project, networks: &[String]) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    if networks.is_empty() {
        return Ok(out);
    }
    let drawn_nets = tagged(sender.as_ref(), &crate::pipedraw::PLAN_LAYERS, crate::pipedraw::TAG_KIND)?;
    let drawn_marks = tagged(sender.as_ref(), &[crate::confdraw::LAYER_UTIL_CONF], crate::confdraw::TAG_KIND)?;
    let drawn_views = tagged(sender.as_ref(), &crate::sview::SECTION_LAYERS, "SVIEW")?;
    // The saved check runs again whether or not its markers are drawn
    // here: the networks it read changed.
    let old = itf::load_conflicts(&project.dir);
    let set = match &old {
        Some(s) => match itf::run(&project.core(), &s.options) {
            Ok(mut set) => {
                set.shown = s.shown;
                match itf::save_conflicts(&project.dir, &set) {
                    Ok(_) => {
                        out.conflicts = Some(set.conflicts.len());
                        Some(set)
                    }
                    Err(e) => {
                        out.lines.push(format!("  Conflict check not saved: {e}"));
                        None
                    }
                }
            }
            Err(e) => {
                out.lines.push(format!("  Conflict check not run again: {e}"));
                None
            }
        },
        None => None,
    };
    let to_draw: Vec<&String> = networks.iter().filter(|n| drawn_nets.contains_key(&n.to_lowercase())).collect();
    let marks_old = drawn_marks.get(crate::confdraw::TAG_NAME);
    let touches = !to_draw.is_empty() || (set.is_some() && marks_old.is_some()) || !drawn_views.is_empty();
    if !touches {
        return Ok(out);
    }
    request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: redraw utilities after save".into() })?;
    let mut layers: Vec<(&str, i16)> = crate::pipedraw::LAYER_COLORS.to_vec();
    layers.push((crate::confdraw::LAYER_UTIL_CONF, 1));
    let result = (|| -> Result<(), String> {
        add_layers(sender.as_ref(), &layers)?;
        let h = project.text_height();
        for name in to_draw {
            let (real, net) = match pipenet::load_network(&project.dir, name) {
                Ok(x) => x,
                Err(e) => {
                    out.lines.push(format!("  Network '{name}' not redrawn: {e}"));
                    continue;
                }
            };
            let r = pipenet::load_results(&project.dir, &real);
            let mut ents = crate::pipedraw::plan_entities(&net, r.as_ref(), h);
            ents.extend(crate::pipedraw::entities_3d(&net));
            remove_entities(sender, &drawn_nets[&name.to_lowercase()])?;
            add_tagged(sender.as_ref(), ents, &Tag::bare(crate::pipedraw::TAG_KIND, &real))?;
            out.drawn.push(real);
        }
        if let (Some(set), Some(old)) = (&set, marks_old) {
            remove_entities(sender, old)?;
            if set.shown {
                let mut ents = crate::confdraw::plan_entities(set, h);
                ents.extend(crate::confdraw::entities_3d(set));
                add_tagged(sender.as_ref(), ents, &Tag::bare(crate::confdraw::TAG_KIND, crate::confdraw::TAG_NAME))?;
            }
            out.markers = true;
        }
        let aligns: Vec<String> = project.core().alignments().into_iter().filter_map(|d| d.name).collect();
        let aligns: Vec<&str> = aligns.iter().map(String::as_str).collect();
        out.section_views = crate::corridor_watch::redraw_section_views(sender, project, &aligns, &drawn_views, &mut out.lines);
        Ok(())
    })();
    let _ = request(sender.as_ref(), PluginRequest::EndUndoGroup);
    let _ = request(sender.as_ref(), PluginRequest::BumpGeometry);
    let _ = request(sender.as_ref(), PluginRequest::SetDirty);
    result?;
    for line in &out.lines {
        crate::history_watch::push_output(sender.as_ref(), line);
    }
    let mut msg = format!("Civil-OCS: after the Utilities save: redrawn {}", if out.drawn.is_empty() { "no network drawn here".to_owned() } else { format!("{} {}", if out.drawn.len() == 1 { "network" } else { "networks" }, out.drawn.join(", ")) });
    if let Some(n) = out.conflicts {
        msg.push_str(&format!("; conflict check run again ({})", counted(n, "finding")));
    }
    if out.section_views > 0 {
        msg.push_str(&format!("; {}", counted(out.section_views, "section view group")));
    }
    let _ = request(sender.as_ref(), PluginRequest::PushInfo(msg));
    Ok(out)
}

/// `n` things, in words: `1 surface`, `3 surfaces` (the messages read
/// `1 surface(s)`).
fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw;
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{EntityPage, EntityType, ExtendedDataRecord, Handle, PluginRequestError, XDataValue};
    use std::collections::HashMap;
    use ocs_plugin_api::ipc::protocol::PluginResponse;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    struct Fake {
        log: Mutex<Vec<PluginRequest>>,
        entities: HashMap<String, Vec<EntityType>>,
        next_handle: AtomicU64,
    }

    impl PluginRequestSender for Fake {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = query["layer"].as_str().unwrap_or_default();
                    let entities = self.entities.get(layer).cloned().unwrap_or_default();
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(entities) => PluginResponse::Handles((0..entities.len()).map(|_| Handle::new(self.next_handle.fetch_add(1, Ordering::Relaxed))).collect()),
                PluginRequest::RemoveEntity { .. } => PluginResponse::Bool(true),
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    fn tagged_line(handle: u64, layer: &str, tag: (&str, &str)) -> EntityType {
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        line.common.handle = Handle::new(handle);
        line.common.layer = layer.into();
        let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
        record.add_value(XDataValue::String(tag.0.into()));
        record.add_value(XDataValue::String(tag.1.into()));
        line.common.extended_data.upsert_record(record);
        EntityType::Line(line)
    }

    fn project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        civil_engine::test_support::utility_project(&p.dir);
        p
    }

    #[test]
    fn a_utilities_save_redraws_the_drawn_network_and_its_markers_in_one_group() {
        let p = project("uw-redraw");
        // A conflict check was run and drawn; the Storm network is drawn,
        // Water is not.
        let set = itf::run(&p.core(), &itf::CheckOptions { networks: vec![], surface: "EG".into(), alignment: "Main".into() }).unwrap();
        let before = set.conflicts.len();
        itf::save_conflicts(&p.dir, &set).unwrap();
        let mut fake = Fake { log: Mutex::new(Vec::new()), entities: HashMap::new(), next_handle: AtomicU64::new(100) };
        let lp = crate::pipedraw::layer(pipenet::NetKind::Storm, crate::pipedraw::Lay::Pipe);
        fake.entities.entry(lp.into()).or_default().push(tagged_line(7, lp, (crate::pipedraw::TAG_KIND, "Storm")));
        fake.entities.entry(crate::confdraw::LAYER_UTIL_CONF.into()).or_default().push(tagged_line(9, crate::confdraw::LAYER_UTIL_CONF, (crate::confdraw::TAG_KIND, crate::confdraw::TAG_NAME)));
        // The watcher is bound; the window saves Storm with P1 raised into
        // the water pipe; the watcher's poll names it.
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        let (_, mut storm) = pipenet::load_network(&p.dir, "Storm").unwrap();
        storm.pipes[0].inv_start = 98.6;
        civil_engine::history::apply_networks(&p.core(), &[("Storm".into(), storm)], &["Main".into()], "Utilities designer").unwrap();
        let what = w.poll(Some(&p.dir)).expect("a redraw");
        assert_eq!((what.networks.clone(), what.profiles.clone()), (vec!["Storm".to_owned()], vec!["Main".to_owned()]));

        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let out = run(&sender, &p, &what.networks).unwrap();
        assert_eq!(out.drawn, ["Storm"]);
        assert!(out.markers);
        let after = out.conflicts.expect("the check ran again");
        assert!(after > before, "the raised pipe adds a crossing finding: {before} -> {after}");
        assert_eq!(itf::load_conflicts(&p.dir).unwrap().conflicts.len(), after, "saved");
        let log = fake.log.lock().unwrap();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
        let begin = pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("an undo group");
        let end = pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        for h in [7, 9] {
            let removed = pos(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(h))).expect("old entity removed");
            assert!(begin < removed && removed < end);
        }
        let adds = log.iter().filter(|r| matches!(r, PluginRequest::AddEntities(_))).count();
        assert_eq!(adds, 2, "the network and the markers");
    }

    #[test]
    fn nothing_drawn_here_adds_nothing() {
        let p = project("uw-none");
        let fake = Arc::new(Fake { log: Mutex::new(Vec::new()), entities: HashMap::new(), next_handle: AtomicU64::new(1) });
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let out = run(&sender, &p, &["Storm".into()]).unwrap();
        assert!(out.drawn.is_empty() && out.conflicts.is_none());
        assert!(!fake.log.lock().unwrap().iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. } | PluginRequest::AddEntities(_))));
    }
}
