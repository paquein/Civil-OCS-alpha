//! F2.3 drawing cue (SPEC F2, B6): a drawn corridor or surface that is out
//! of date gets a small amber `OUT OF DATE` text on `C-ANNO-STALE` beside
//! where its name shows (a corridor's first region label, a surface's
//! top-left corner); a rebuild takes it away. The text carries the object's
//! own `CIVIL` tag, so selecting it shows the object (and why it is out of
//! date) in Civil Properties.
//!
//! The project folder is the truth: [`sync`] makes the drawing's cues match
//! the out-of-date state there, adding and removing only what differs. It
//! runs where every command ends ([`crate::commands`]'s summary line) and
//! after the save watcher, inside their undo step, so one Undo takes the
//! cue back with the rebuild or the edit.

use crate::draw::{self, Tag};
use crate::project::Project;
use civil_engine::alignment::Alignment;
use civil_engine::{corridor_state, surface_state};
use ocs_plugin_api::host::codec::entities::{TextHorizontalAlignment as H, TextVerticalAlignment as Va};
use ocs_plugin_api::host::{EntityType, Handle, HostApi};

/// The cue's layer (amber).
pub const LAYER_STALE: &str = "C-ANNO-STALE";
/// ACI 40: amber.
pub const STALE_COLOR: i16 = 40;
pub const CUE_TEXT: &str = "OUT OF DATE - RD_REBUILD";

/// One cue the drawing should have: the object's tag and the text.
pub struct Cue {
    pub tag: Tag,
    pub entity: EntityType,
}

/// The out-of-date corridors and surfaces of `p`, as (kind, name).
pub fn stale(p: &Project) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = corridor_state::out_of_date(&p.dir).into_iter().map(|s| ("CORR", s.name)).collect();
    out.extend(surface_state::out_of_date(&p.dir).into_iter().map(|s| ("SURF", s.name)));
    out
}

/// Where a corridor's cue goes: just ahead of its first region's start on
/// the alignment, a text height up and right (the region label sits on that
/// boundary), with the alignment's label text height.
fn corridor_cue(p: &Project, name: &str) -> Option<EntityType> {
    let c = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(name))?;
    let a = Alignment::new(&p.alignment(&c.alignment).ok()?).ok()?;
    let start = c.effective_regions(&a).first().map(|r| r.start)?;
    let at = a.point_at_station(start).ok()?;
    let h = p.label_set_for(&c.alignment).text_height;
    Some(crate::sview::text(CUE_TEXT.into(), (at.e + h, at.n + h), h, H::Left, Va::Bottom, LAYER_STALE))
}

/// A surface's cue: above its top-left corner.
fn surface_cue(p: &Project, name: &str) -> Option<EntityType> {
    let s = p.surface(name).ok()?;
    let (mut x, mut y) = (f64::INFINITY, f64::NEG_INFINITY);
    for v in &s.tin.vertices {
        x = x.min(v[0]);
        y = y.max(v[1]);
    }
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let h = p.label_set().text_height;
    Some(crate::sview::text(CUE_TEXT.into(), (x, y + h), h, H::Left, Va::Bottom, LAYER_STALE))
}

/// The tags of the cues wanted: the `stale` objects that are drawn.
pub fn wanted(stale: &[(&'static str, String)], drawn: &dyn Fn(&str, &str) -> bool) -> Vec<Tag> {
    stale.iter().filter(|(kind, name)| drawn(kind, name)).map(|(kind, name)| Tag::bare(kind, name)).collect()
}

/// The text of the cue `tag`; `None` when the object has no place for one
/// (a surface with no TIN, a corridor whose alignment can't be read).
fn cue(p: &Project, tag: Tag) -> Option<Cue> {
    let entity = match tag.kind.as_str() {
        "CORR" => corridor_cue(p, &tag.name),
        _ => surface_cue(p, &tag.name),
    }?;
    Some(Cue { tag, entity })
}

/// What to change: the existing cues no longer wanted (handles), and the
/// tags of the wanted ones not there yet. A cue already there stays where
/// it is and its object is not read: a surface's TIN is loaded only to
/// place a new cue, since this runs where every command ends.
pub fn plan(existing: &[(Handle, Tag)], wanted: Vec<Tag>) -> (Vec<Handle>, Vec<Tag>) {
    let same = |a: &Tag, b: &Tag| a.kind == b.kind && a.name.eq_ignore_ascii_case(&b.name);
    let mut gone = Vec::new();
    let mut kept: Vec<&Tag> = Vec::new();
    for (h, t) in existing {
        // One cue per object: a second copy goes too.
        if wanted.iter().any(|w| same(w, t)) && !kept.iter().any(|k| same(k, t)) {
            kept.push(t);
        } else {
            gone.push(*h);
        }
    }
    let add = wanted.into_iter().filter(|w| !kept.iter().any(|k| same(k, w))).collect();
    (gone, add)
}

/// [`sync_undo`] inside the caller's open undo step.
pub fn sync(host: &mut dyn HostApi, p: &Project) -> (usize, usize) {
    sync_undo(host, p, None)
}

/// Make the drawing's cues match `p` through the host. `undo`: the label of
/// the undo step to open when a cue changes, for a caller that has opened
/// none (`None`: the caller's step is open); with nothing to change no step
/// is opened. Returns (removed, added).
pub fn sync_undo(host: &mut dyn HostApi, p: &Project, undo: Option<&str>) -> (usize, usize) {
    let stale = stale(p);
    let existing = draw::tagged_on_layers(host, &[LAYER_STALE]);
    if stale.is_empty() && existing.is_empty() {
        return (0, 0);
    }
    let drawn_corridors = if stale.iter().any(|(k, _)| *k == "CORR") {
        let layers = crate::corrstyle::project_layers(p);
        let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
        draw::drawn_names(host, &layers, "CORR")
    } else {
        Vec::new()
    };
    let drawn_surfaces = if stale.iter().any(|(k, _)| *k == "SURF") { draw::drawn_names(host, &draw::SURFACE_LAYERS, "SURF") } else { Vec::new() };
    let drawn = |kind: &str, name: &str| {
        let list = if kind == "CORR" { &drawn_corridors } else { &drawn_surfaces };
        list.iter().any(|n| n.eq_ignore_ascii_case(name))
    };
    let (gone, add) = plan(&existing, wanted(&stale, &drawn));
    let add: Vec<Cue> = add.into_iter().filter_map(|t| cue(p, t)).collect();
    if gone.is_empty() && add.is_empty() {
        return (0, 0);
    }
    if let Some(label) = undo {
        host.push_undo(&crate::commands::undo_cmd(label));
    }
    for &h in &gone {
        host.remove_entity(h);
    }
    if !add.is_empty() {
        draw::ensure_layers(host);
    }
    let added = add.len();
    for cue in add {
        draw::add_tagged(host, vec![cue.entity], &cue.tag);
    }
    if undo.is_some() {
        // The caller drew nothing itself: the cue is the whole change.
        host.bump_geometry();
        host.set_dirty();
    }
    (gone.len(), added)
}

/// [`sync`] for the save watcher, through its request sender. The caller
/// holds the undo group when it has one; `Ok(true)` when the drawing changed.
pub fn sync_via(sender: &std::sync::Arc<dyn ocs_plugin_api::host::PluginRequestSender>, p: &Project, own_group: bool) -> Result<bool, String> {
    use crate::history_watch::{add_layers, add_tagged, query_civil, remove_entities};
    let stale = stale(p);
    let existing: Vec<(Handle, Tag)> = query_civil(sender.as_ref(), LAYER_STALE)?
        .into_iter()
        .filter_map(|e| {
            let record = e.common().extended_data.get_record(draw::XDATA_APP)?;
            Some((e.common().handle, Tag::from_record(record)?))
        })
        .collect();
    if stale.is_empty() && existing.is_empty() {
        return Ok(false);
    }
    let corridors = if stale.iter().any(|(k, _)| *k == "CORR") {
        let layers = crate::corrstyle::project_layers(p);
        let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
        crate::corridor_watch::tagged(sender.as_ref(), &layers, "CORR")?
    } else {
        Default::default()
    };
    let surfaces = if stale.iter().any(|(k, _)| *k == "SURF") { crate::corridor_watch::tagged(sender.as_ref(), &draw::SURFACE_LAYERS, "SURF")? } else { Default::default() };
    let drawn = |kind: &str, name: &str| if kind == "CORR" { corridors.contains_key(&name.to_lowercase()) } else { surfaces.contains_key(&name.to_lowercase()) };
    let (gone, add) = plan(&existing, wanted(&stale, &drawn));
    let add: Vec<Cue> = add.into_iter().filter_map(|t| cue(p, t)).collect();
    if gone.is_empty() && add.is_empty() {
        return Ok(false);
    }
    use ocs_plugin_api::ipc::protocol::PluginRequest;
    if own_group {
        crate::history_watch::request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: out of date marks".into() })?;
    }
    let result = (|| {
        if !gone.is_empty() {
            remove_entities(sender, &gone)?;
        }
        if !add.is_empty() {
            add_layers(sender.as_ref(), &[(LAYER_STALE, STALE_COLOR)])?;
        }
        for cue in add {
            add_tagged(sender.as_ref(), vec![cue.entity], &cue.tag)?;
        }
        Ok(true)
    })();
    if own_group {
        let _ = crate::history_watch::request(sender.as_ref(), PluginRequest::EndUndoGroup);
        let _ = crate::history_watch::request(sender.as_ref(), PluginRequest::BumpGeometry);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_keeps_what_is_wanted_once_and_adds_only_the_missing() {
        let existing = vec![
            (Handle::new(1), Tag::bare("CORR", "Main Road")),
            (Handle::new(2), Tag::bare("CORR", "main road")),
            (Handle::new(3), Tag::bare("SURF", "EG")),
        ];
        let (gone, add) = plan(&existing, vec![Tag::bare("CORR", "Main Road"), Tag::bare("SURF", "FG")]);
        assert_eq!(gone, [Handle::new(2), Handle::new(3)], "the duplicate and the rebuilt surface go");
        assert_eq!(add.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["FG"]);
        let (gone, add) = plan(&[], Vec::new());
        assert!(gone.is_empty() && add.is_empty());
    }
}
