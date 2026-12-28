//! The camera adapters: one table row per integration domain, each turning a
//! config entry into what can be done with it.
//!
//! Every URL form here is checked against the integration's own code in Home
//! Assistant 2026.11.3 (`components/<domain>/camera.py`, `stream_source`), cited
//! in the adapter's doc comment, and by a test built on the entry the
//! integration really stores (`tests/fixtures`). Where a domain is not read from
//! its entry (its address is computed at run time) it is in [`live`], not
//! guessed. `onvif`, `homekit_controller` and `roborock` become other sources
//! in HASIMP4; until then `onvif` is a live camera like its siblings.

mod foscam;
mod generic;
mod live;
mod mjpeg;
mod url;
mod yaml_ffmpeg;

use oxrtc_core::spec::SourceSpec;

use super::{ConfigEntry, Shape};

/// What an adapter made of an entry.
pub(super) enum Built {
    /// An address the files hold.
    Static { spec: SourceSpec, shape: Shape },
    /// An address only the live API can give.
    NeedsLive(String),
    /// Nothing can serve it; the reason.
    Unsupported(String),
}

/// One row of the table.
struct Adapter {
    domain: &'static str,
    build: fn(&ConfigEntry) -> Built,
}

const ADAPTERS: &[Adapter] = &[
    Adapter { domain: "foscam", build: foscam::build },
    Adapter { domain: "generic", build: generic::build },
    Adapter { domain: "mjpeg", build: mjpeg::build },
];

/// What `entry` comes to, or nothing when its domain is not a camera
/// integration this table knows (the caller decides about a camera entity of
/// such a domain).
pub(super) fn build(entry: &ConfigEntry) -> Option<Built> {
    if let Some(adapter) = ADAPTERS.iter().find(|adapter| adapter.domain == entry.domain) {
        return Some((adapter.build)(entry));
    }
    live::is_live(&entry.domain).then(|| Built::NeedsLive(live::REASON.to_owned()))
}

/// The entry's user name and password, when it has both: what an integration
/// that puts a login into an address needs.
fn entry_credentials(entry: &ConfigEntry) -> Option<(&str, &str)> {
    Some((entry.text("username")?, entry.text("password")?))
}

/// The domains of the live table, for the test that holds it to its order.
#[cfg(test)]
pub(super) fn live_domains() -> impl Iterator<Item = &'static str> {
    live::LIVE_DOMAINS.iter().map(|row| row.domain)
}

/// What a platform entry of `configuration.yaml` is: the name Home Assistant
/// gives it without a `name:`, and what its source is. The entries `generic`
/// and `mjpeg` took in YAML before they were config entries (Home Assistant
/// 2026.11.3 has neither as a platform: an older installation does) go through
/// the same adapters as the stored ones, the YAML keys being the entry's
/// options.
pub(super) struct Platform {
    pub default_name: &'static str,
    pub built: Built,
}

/// The platform `platform` of a `camera:` list, or nothing when it is not one
/// a file can give an address for or name.
pub(super) fn build_yaml(platform: &str, config: &serde_json::Map<String, serde_json::Value>) -> Option<Platform> {
    let entry = || ConfigEntry {
        entry_id: String::new(),
        domain: platform.to_owned(),
        title: String::new(),
        data: serde_json::Map::new(),
        options: config.clone(),
        source: None,
        disabled_by: None,
    };
    match platform {
        "ffmpeg" => Some(Platform { default_name: yaml_ffmpeg::DEFAULT_NAME, built: yaml_ffmpeg::build(config) }),
        "generic" => Some(Platform { default_name: "Generic Camera", built: generic::build(&entry()) }),
        "mjpeg" => Some(Platform { default_name: "Mjpeg Camera", built: mjpeg::build(&entry()) }),
        other if live::is_live(other) => {
            Some(Platform { default_name: "", built: Built::NeedsLive(live::REASON.to_owned()) })
        }
        _ => None,
    }
}
