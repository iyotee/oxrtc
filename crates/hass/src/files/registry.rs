//! `.storage/core.entity_registry` and `.storage/core.device_registry`: the
//! names an operator gave, and which entry each camera entity belongs to.

use serde::Deserialize;

use super::lenient::lenient_opt_string;
use super::storage::{Records, StorageFile, read_records};
use super::{FileError, MAX_CAMERA_ENTITIES, MAX_DEVICES};

/// One entity of the registry (only `camera.*` ones are kept).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entity {
    /// `camera.front_door`.
    pub entity_id: String,
    /// The integration that owns it.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub platform: Option<String>,
    /// The config entry it belongs to (a YAML camera has none).
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub config_entry_id: Option<String>,
    /// The device it belongs to.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub device_id: Option<String>,
    /// The name the operator gave it.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub name: Option<String>,
    /// The name the integration gave it.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub original_name: Option<String>,
    /// The integration's own identifier for it (a number in a few old files
    /// is no identifier: it reads as none).
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub unique_id: Option<String>,
    /// Who disabled it (`user`, `integration`, `config_entry`...).
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub disabled_by: Option<String>,
    /// Who hides it from the interface.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub hidden_by: Option<String>,
}

/// One device of the registry: the name a person gave a camera is often on
/// its device, not on its entity.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Device {
    /// The device's id (what an entity's `device_id` names).
    pub id: String,
    /// The name the integration gave it.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub name: Option<String>,
    /// The name the operator gave it.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub name_by_user: Option<String>,
}

/// The camera entities of `core.entity_registry` in `bytes`: every entity
/// whose id starts with `camera.`, at most [`MAX_CAMERA_ENTITIES`]. The other
/// entities of a large home are looked at and dropped.
pub fn read_entities(bytes: &[u8]) -> Result<Records<Entity>, FileError> {
    read_records(
        StorageFile::EntityRegistry,
        bytes,
        |entity: &Entity| entity.entity_id.starts_with("camera."),
        MAX_CAMERA_ENTITIES,
    )
}

/// The devices of `core.device_registry` in `bytes`, at most [`MAX_DEVICES`].
pub fn read_devices(bytes: &[u8]) -> Result<Records<Device>, FileError> {
    read_records(StorageFile::DeviceRegistry, bytes, |_: &Device| true, MAX_DEVICES)
}
