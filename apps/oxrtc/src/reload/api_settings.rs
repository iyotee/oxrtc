//! The API's settings, live (PLAN-F22-CONFIG.md `F22RL3`, D187). The keys
//! here are the ones [`oxrtc_api::Settings`] holds and a request reads at its
//! top:
//!
//! | key | what reads the new value |
//! |---|---|
//! | `api.username`, `api.password`, `api.token`, `api.allow_unauthenticated` | the next request's authentication; a changed credential ends every web login session |
//! | `api.allow_*` (the ten permissions) | the next request that changes the server |
//! | `api.origin` | the next request's cross-site rule and CORS answer, the next `/api/ws` handshake |
//! | `api.frame_ancestors` | the next page served |
//! | `api.web_ui` | the next request for a page |
//! | `api.reported_version` | the next `GET /api` |
//! | `api.username`, `api.password` as the ONVIF device's fallback pair | the device at `/onvif/`, when it has no `onvif.username`: its next request |
//! | `api.local_auth` | nothing: oxrtc always authenticates loopback callers (D7), so the key never had an effect to move |
//!
//! A candidate that would leave the API with no credential and no
//! `api.allow_unauthenticated`, or with half of a Basic pair, is a failed
//! prepare: the old settings stay (D7 holds through a reload as it does at
//! start). A WebSocket or WHEP session that is open keeps playing: it was
//! granted when it began.

use oxrtc_api::{Settings, SettingsHandle, Swapped};
use oxrtc_onvif_server::Credential;

use super::{Applied, Change, Component, Prepared};
use crate::onvif_device::Guard;

/// Applies the live API settings to a running API.
pub struct ApiSettingsComponent {
    handle: SettingsHandle,
    /// The ONVIF device, which falls back to the API's Basic pair: it follows.
    onvif: Option<Guard>,
}

impl ApiSettingsComponent {
    /// A component that changes the settings `handle` holds.
    pub fn new(handle: SettingsHandle) -> Self {
        Self { handle, onvif: None }
    }

    /// Also moves the credential of the served ONVIF device that falls back to
    /// the API's Basic pair (`/onvif/` must not go on taking a password the
    /// operator has just replaced).
    #[must_use]
    pub(crate) fn with_onvif(mut self, guard: Option<Guard>) -> Self {
        self.onvif = guard;
        self
    }
}

struct PreparedSettings {
    handle: SettingsHandle,
    wanted: Settings,
    onvif: Option<(Guard, Option<Credential>)>,
}

/// What a commit says in the log: the groups that moved, never a value.
fn moved(swapped: Swapped) -> String {
    [
        (swapped.credential, "credential"),
        (swapped.permissions, "permissions"),
        (swapped.origin, "origin"),
        (swapped.framing, "frame_ancestors"),
        (swapped.web_ui, "web_ui"),
        (swapped.reported_version, "reported_version"),
    ]
    .iter()
    .filter_map(|(on, name)| on.then_some(*name))
    .collect::<Vec<_>>()
    .join(",")
}

impl Prepared for PreparedSettings {
    fn commit(self: Box<Self>) -> Applied {
        let open = self.wanted.is_unauthenticated();
        if let Some((guard, credential)) = self.onvif {
            guard.apply(credential);
        }
        let swapped = self.handle.apply(self.wanted);
        if swapped.any() {
            tracing::info!(moved = %moved(swapped), "reload: api settings applied");
        }
        if open {
            // As the start says it: an open API is an explicit opt-in, and a
            // logged one, every time a reload keeps it.
            tracing::warn!("api: no credentials (api.allow_unauthenticated: true): every caller controls the server");
        }
        Applied::default()
    }
}

impl Component for ApiSettingsComponent {
    fn name(&self) -> &'static str {
        "api-settings"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        PREFIXES
    }

    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let wanted = Settings::from_config(&change.new.api).map_err(|e| oxrtc_core::spec::redact(&e.to_string()))?;
        let onvif = match &self.onvif {
            Some(guard) => Some((guard.clone(), guard.credential(&change.new, wanted.is_unauthenticated())?)),
            None => None,
        };
        Ok(Box::new(PreparedSettings { handle: self.handle.clone(), wanted, onvif }))
    }
}

/// The key paths this component answers for.
const PREFIXES: &[&str] = &[
    "api.username",
    "api.password",
    "api.token",
    "api.allow_unauthenticated",
    "api.local_auth",
    "api.allow_stream_changes",
    "api.allow_config_read",
    "api.allow_config_write",
    "api.allow_restart",
    "api.allow_exit",
    "api.allow_reload",
    "api.allow_kick",
    "api.allow_hooks_test",
    "api.allow_path_changes",
    "api.allow_talk",
    "api.allow_ingest",
    "api.origin",
    "api.frame_ancestors",
    "api.reported_version",
    "api.web_ui",
];

#[cfg(test)]
mod tests;
