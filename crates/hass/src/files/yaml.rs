//! The cameras written in Home Assistant's YAML, as [`Candidate`]s beside the
//! ones the config entries give.
//!
//! A YAML camera has no config entry and, unless it sets a `unique_id`, no
//! entry in the entity registry: Home Assistant makes its entity id from its
//! name (`camera.` and the slug, [`super::slug`]; a second camera whose name
//! gives the same slug is `_2`). With a `unique_id` the registry may have given
//! it another id or name, and then the registry's wins: the two readings are
//! joined on the `platform` and the `unique_id`.

use std::collections::HashSet;

use serde_json::Value;

use super::adapters::{self, Built};
use super::candidates::{clean, info_of};
use super::slug::camera_entity_id;
use super::yaml_load::RawCamera;
use super::{CameraEntity, Candidate, Entity, Kind};

/// The candidates of `cameras`, in file order. A platform the adapters do not
/// know is left out (Home Assistant has one for many sensors and cloud
/// services, and nothing a file says about them is an address).
pub fn yaml_candidates(cameras: &[RawCamera], entities: &[Entity]) -> Vec<Candidate> {
    // The ids the registry holds are taken: Home Assistant gives a camera
    // whose name makes one of them the next free `_2`.
    let mut taken: HashSet<String> = entities.iter().map(|e| e.entity_id.clone()).collect();
    let mut out = Vec::new();
    for camera in cameras {
        let Some(platform) = adapters::build_yaml(&camera.platform, &camera.config) else {
            tracing::debug!(platform = %clean(&camera.platform), "hass: a YAML camera platform with no adapter is left out");
            continue;
        };
        let given = camera.config.get("name").and_then(scalar_text).map(|name| clean(&name)).filter(|n| !n.is_empty());
        let Some(name) =
            given.or_else(|| (!platform.default_name.is_empty()).then(|| platform.default_name.to_owned()))
        else {
            continue;
        };
        let domain = clean(&camera.platform);
        let unique_id = camera.config.get("unique_id").and_then(scalar_text).map(|id| clean(&id));
        let registered = unique_id.as_deref().and_then(|id| {
            entities.iter().find(|e| {
                e.config_entry_id.is_none()
                    && e.unique_id.as_deref() == Some(id)
                    && e.platform.as_deref() == Some(&domain)
            })
        });
        let entity = match registered {
            Some(entity) => Some(CameraEntity {
                entity_id: clean(&entity.entity_id),
                name: entity.name.as_deref().map(clean).or_else(|| Some(name.clone())),
                original_name: entity.original_name.as_deref().map(clean).or_else(|| Some(name.clone())),
                unique_id: unique_id.clone(),
                disabled: entity.disabled_by.is_some(),
            }),
            None => unique_entity_id(&name, &mut taken).map(|entity_id| CameraEntity {
                entity_id,
                name: Some(name.clone()),
                original_name: None,
                unique_id: unique_id.clone(),
                disabled: false,
            }),
        };
        let kind = if entity.as_ref().is_some_and(|e| e.disabled) {
            Kind::Unsupported("its camera entity is disabled in Home Assistant".to_owned())
        } else {
            match platform.built {
                Built::Static { spec, shape } => Kind::Static { spec, shape },
                Built::NeedsLive(reason) => Kind::NeedsLive(reason),
                Built::Unsupported(reason) => Kind::Unsupported(reason),
            }
        };
        out.push(Candidate {
            // A key of its own, so that a camera with no entity id (a name
            // this build cannot slugify) is still told apart in an ambiguity.
            entry_id: format!("yaml:{domain}:{name}"),
            info: info_of(&domain, &kind),
            domain,
            title: name,
            device_name: None,
            entities: entity.into_iter().collect(),
            kind,
        });
    }
    out
}

/// A text, a number or a boolean as text (`name: 2` is the name "2").
fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `camera.<slug>`, then `camera.<slug>_2`, `_3`... for a name that repeats.
fn unique_entity_id(name: &str, taken: &mut HashSet<String>) -> Option<String> {
    let base = camera_entity_id(name)?;
    let mut candidate = base.clone();
    let mut n = 2usize;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{base}_{n}");
        n += 1;
    }
    Some(candidate)
}

#[cfg(test)]
#[path = "yaml_tests.rs"]
mod tests;
