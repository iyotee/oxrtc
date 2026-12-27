//! `.storage/core.config_entries`: the integrations an operator set up.

use std::fmt;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::lenient::{lenient_map, lenient_opt_string, lenient_string};
use super::storage::{Records, StorageFile, read_records};
use super::{FileError, MAX_ENTRIES};

/// One config entry. `data` and `options` hold what the integration stored,
/// passwords included: they are never printed (see the `Debug`) and are read
/// through [`ConfigEntry::text`] and friends, so a reviewer can grep every
/// place a stored value is taken out.
#[derive(Clone, PartialEq, Deserialize)]
pub struct ConfigEntry {
    /// Home Assistant's id for the entry.
    pub entry_id: String,
    /// The integration (`generic`, `mjpeg`, `onvif`...).
    pub domain: String,
    /// The title the operator sees; for a camera set up by address, derived
    /// from its host (`127_0_0_1`).
    #[serde(default, deserialize_with = "lenient_string")]
    pub title: String,
    /// What the user entered when the entry was created.
    #[serde(default, deserialize_with = "lenient_map")]
    pub data: Map<String, Value>,
    /// What the user changed afterwards (the generic camera keeps everything
    /// here).
    #[serde(default, deserialize_with = "lenient_map")]
    pub options: Map<String, Value>,
    /// `user`, `system`, `onboarding`, `discovery`...
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub source: Option<String>,
    /// Who disabled the entry (`user`), when it is.
    #[serde(default, deserialize_with = "lenient_opt_string")]
    pub disabled_by: Option<String>,
}

impl ConfigEntry {
    /// A text value of `options`, else of `data`, else nothing (a number or a
    /// boolean is not a text). Empty text is nothing.
    pub fn text(&self, key: &str) -> Option<&str> {
        text_of(&self.options, key).or_else(|| text_of(&self.data, key))
    }

    /// A text value inside the `advanced` section of `options` (Home
    /// Assistant 2026.11 moved some generic camera keys there), else the same
    /// key at the top level (an entry not migrated yet).
    pub fn advanced_text(&self, key: &str) -> Option<&str> {
        self.advanced().and_then(|section| text_of(section, key)).or_else(|| self.text(key))
    }

    /// A yes/no value, as [`ConfigEntry::advanced_text`] looks for it.
    pub fn advanced_flag(&self, key: &str) -> Option<bool> {
        self.advanced()
            .and_then(|section| section.get(key))
            .or_else(|| self.options.get(key))
            .or_else(|| self.data.get(key))
            .and_then(Value::as_bool)
    }

    /// A number of `options` or `data`, whole numbers included.
    pub fn number(&self, key: &str) -> Option<f64> {
        self.advanced()
            .and_then(|section| section.get(key))
            .or_else(|| self.options.get(key))
            .or_else(|| self.data.get(key))
            .and_then(Value::as_f64)
    }

    /// An integer of `data` or `options`.
    pub fn integer(&self, key: &str) -> Option<i64> {
        self.data.get(key).or_else(|| self.options.get(key)).and_then(Value::as_i64)
    }

    fn advanced(&self) -> Option<&Map<String, Value>> {
        self.options.get("advanced").and_then(Value::as_object)
    }
}

fn text_of<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str).filter(|text| !text.is_empty())
}

impl fmt::Debug for ConfigEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigEntry")
            .field("entry_id", &self.entry_id)
            .field("domain", &self.domain)
            .field("title", &self.title)
            .field("source", &self.source)
            .field("disabled_by", &self.disabled_by)
            .field("data_keys", &self.data.len())
            .field("option_keys", &self.options.len())
            .finish()
    }
}

/// The config entries of `core.config_entries` in `bytes`, at most
/// [`MAX_ENTRIES`]. A record that is not an entry (no `entry_id` or `domain`)
/// is counted in [`Records::skipped`] and the rest is read.
pub fn read_config_entries(bytes: &[u8]) -> Result<Records<ConfigEntry>, FileError> {
    read_records(StorageFile::ConfigEntries, bytes, |_: &ConfigEntry| true, MAX_ENTRIES)
}
