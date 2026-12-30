//! XDATA the way the real host keeps it, for the unit tests' fake hosts.
//!
//! The real host (`OpenCADStudio` `src/app/plugin_host.rs`) keeps a record
//! on the entity itself: `add_entity` and `add_entities` store the entity
//! with the `extended_data` it came with, `write_record` replaces the
//! application's record on the entity, and `read_record` and
//! `query_entities` answer from the entity. So a tag sent on the entity in
//! an `AddEntities` batch (`draw::add_tagged`) reads back like one written
//! with `WriteRecord`.
//!
//! The fake hosts also keep a `records` map (handle to the `CIVIL` record)
//! that many tests read or seed directly. These helpers keep the map and the
//! entity in step, so both views agree with the real host.

use std::collections::HashMap;

use ocs_plugin_api::host::{Document, EntityType, ExtendedDataRecord, Handle};

pub(crate) type Records = HashMap<u64, ExtendedDataRecord>;

/// `HostApi::add_entity`: the entity keeps its XDATA, and a `CIVIL` record
/// on it is listed in `records`.
pub(crate) fn add_entity(doc: &mut Document, records: &mut Records, entity: EntityType) -> Handle {
    let record = entity.common().extended_data.get_record(crate::draw::XDATA_APP).cloned();
    let h = doc.add_entity(entity).expect("add entity");
    if let Some(r) = record {
        records.insert(u64::from(h), r);
    }
    h
}

/// `HostApi::read_record`: the listed record, else the one on the entity.
pub(crate) fn read_record<'a>(doc: &'a Document, records: &'a Records, handle: Handle, app_name: &str) -> Option<&'a ExtendedDataRecord> {
    records
        .get(&u64::from(handle))
        .filter(|r| r.application_name == app_name)
        .or_else(|| doc.get_entity(handle)?.common().extended_data.get_record(app_name))
}

/// `HostApi::write_record`: replaces the application's record on the
/// entity; `false` when there is no such entity.
pub(crate) fn write_record(doc: &mut Document, records: &mut Records, handle: Handle, record: ExtendedDataRecord) -> bool {
    let Some(entity) = doc.get_entity_mut(handle) else {
        return false;
    };
    entity.common_mut().extended_data.upsert_record(record.clone());
    records.insert(u64::from(handle), record);
    true
}

/// `HostApi::remove_record`: `true` when a record was removed.
pub(crate) fn remove_record(doc: &mut Document, records: &mut Records, handle: Handle, app_name: &str) -> bool {
    let key = u64::from(handle);
    let listed = records.get(&key).is_some_and(|r| r.application_name == app_name);
    if listed {
        records.remove(&key);
    }
    let mut on_entity = false;
    if let Some(entity) = doc.get_entity_mut(handle) {
        let xd = &mut entity.common_mut().extended_data;
        let kept: Vec<ExtendedDataRecord> = xd.records().iter().filter(|r| r.application_name != app_name).cloned().collect();
        on_entity = kept.len() != xd.records().len();
        if on_entity {
            xd.clear();
            for r in kept {
                xd.add_record(r);
            }
        }
    }
    listed || on_entity
}

/// [`read_record`] for a fake host that keeps no `records` map.
pub(crate) fn read_on_entity<'a>(doc: &'a Document, handle: Handle, app_name: &str) -> Option<&'a ExtendedDataRecord> {
    doc.get_entity(handle)?.common().extended_data.get_record(app_name)
}

/// [`write_record`] for a fake host that keeps no `records` map.
pub(crate) fn write_on_entity(doc: &mut Document, handle: Handle, record: ExtendedDataRecord) -> bool {
    write_record(doc, &mut Records::new(), handle, record)
}

/// [`remove_record`] for a fake host that keeps no `records` map.
pub(crate) fn remove_on_entity(doc: &mut Document, handle: Handle, app_name: &str) -> bool {
    remove_record(doc, &mut Records::new(), handle, app_name)
}
