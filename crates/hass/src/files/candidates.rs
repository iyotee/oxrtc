//! The join: config entries, the camera entities of the registry and the
//! device registry, put together into [`Candidate`]s.

use std::collections::HashMap;

use super::adapters::{self, Built};
use super::{CameraEntity, Candidate, ConfigEntry, Device, Entity, Kind, MAX_NAME_BYTES, Shape};

/// Camera entities kept on one candidate.
const MAX_ENTITIES_PER_ENTRY: usize = 64;

/// One candidate for every config entry that is a camera: an entry of a
/// domain the adapters know, or any entry that owns a `camera.*` entity (its
/// integration is then said to be one the files do not describe, for the live
/// API). The order is the file's. Entities without an entry (a camera written
/// in YAML) are not here: that is HASIMP3.
pub fn candidates(entries: &[ConfigEntry], entities: &[Entity], devices: &[Device]) -> Vec<Candidate> {
    let mut by_entry: HashMap<&str, Vec<&Entity>> = HashMap::new();
    for entity in entities.iter().filter(|entity| entity.entity_id.starts_with("camera.")) {
        if let Some(id) = entity.config_entry_id.as_deref() {
            by_entry.entry(id).or_default().push(entity);
        }
    }
    let devices: HashMap<&str, &Device> = devices.iter().map(|device| (device.id.as_str(), device)).collect();
    entries
        .iter()
        .filter_map(|entry| {
            let own = by_entry.get(entry.entry_id.as_str()).map(Vec::as_slice).unwrap_or_default();
            candidate(entry, own, &devices)
        })
        .collect()
}

fn candidate(entry: &ConfigEntry, own: &[&Entity], devices: &HashMap<&str, &Device>) -> Option<Candidate> {
    let domain = clean(&entry.domain);
    let built = match adapters::build(entry) {
        Some(built) => built,
        None if own.is_empty() => return None,
        None => Built::NeedsLive(format!("integration {domain} is not read from Home Assistant's files")),
    };
    let kind = if entry.disabled_by.is_some() {
        Kind::Unsupported("the entry is disabled in Home Assistant".to_owned())
    } else if !own.is_empty() && own.iter().all(|entity| entity.disabled_by.is_some()) {
        Kind::Unsupported("its camera entity is disabled in Home Assistant".to_owned())
    } else {
        match built {
            Built::Static { spec, shape } => Kind::Static { spec, shape },
            Built::NeedsLive(reason) => Kind::NeedsLive(reason),
            Built::Unsupported(reason) => Kind::Unsupported(reason),
        }
    };
    let info = info_of(&domain, &kind);
    let device_name = own
        .iter()
        .filter_map(|entity| entity.device_id.as_deref())
        .find_map(|id| devices.get(id))
        .and_then(|device| device.name_by_user.as_deref().or(device.name.as_deref()))
        .map(clean);
    let entities = own
        .iter()
        .take(MAX_ENTITIES_PER_ENTRY)
        .map(|entity| CameraEntity {
            entity_id: clean(&entity.entity_id),
            name: entity.name.as_deref().map(clean),
            original_name: entity.original_name.as_deref().map(clean),
            unique_id: entity.unique_id.as_deref().map(clean),
            disabled: entity.disabled_by.is_some(),
        })
        .collect();
    Some(Candidate {
        entry_id: clean(&entry.entry_id),
        domain,
        title: clean(&entry.title),
        device_name,
        entities,
        kind,
        info,
    })
}

/// A name from a file: control characters dropped (a name ends up in a log and
/// in a page), cut at [`MAX_NAME_BYTES`] on a character boundary.
pub(super) fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_NAME_BYTES));
    for ch in text.chars().filter(|ch| !ch.is_control()) {
        if out.len() + ch.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

/// The short text of a listing: `generic · rtsp · static`, `reolink · live`.
pub(super) fn info_of(domain: &str, kind: &Kind) -> String {
    match kind {
        Kind::Static { spec, shape } => {
            let what = if *shape == Shape::Snapshot { "snapshot" } else { spec.scheme() };
            format!("{domain} · {what} · static")
        }
        Kind::NeedsLive(_) => format!("{domain} · live"),
        Kind::Unsupported(_) => format!("{domain} · unusable"),
    }
}
