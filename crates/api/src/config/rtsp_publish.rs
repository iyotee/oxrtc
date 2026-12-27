//! What a client may publish into over RTSP (`rtsp.publish*`, F13P2, D182).
//!
//! go2rtc lets anyone who reaches the port publish into a stream the file
//! declared; MediaMTX lets any user its `authInternalUsers` allows publish
//! under any path its `paths:` name, and the shipped file allows everybody.
//! Here nothing publishes until `rtsp.publish` says so, and then only with a
//! credential (loopback excepted when no credential is set or
//! `rtsp.local_auth` is `false`).

use oxrtc_core::PublishPolicy;
use serde_norway::Value;

use super::yaml::{bounded, invalid, optional};
use super::{ConfigError, RtspSection};

/// The most publications a file may allow at once: more than any machine
/// that runs this keeps up (MediaMTX has no bound at all).
pub const MAX_PUBLISHERS: usize = 4096;

/// `rtsp.publish*`.
#[derive(Clone, PartialEq, Eq)]
pub struct RtspPublish {
    /// `rtsp.publish` (oxrtc only, default `off`): `streams` lets a client
    /// publish into a stream the file or the API made, `any` into any name
    /// that passes the rules (the stream is made for it and goes with it).
    pub policy: PublishPolicy,
    /// `rtsp.publish_username` (oxrtc only): with `publish_password`, what a
    /// publisher must give; `rtsp.username` and `rtsp.password` when unset.
    pub username: Option<String>,
    /// `rtsp.publish_password`.
    pub password: Option<String>,
    /// `rtsp.max_publishers` (oxrtc only): publications at once, over every
    /// protocol; `None` is the registry's default (64).
    pub max_publishers: Option<usize>,
    /// `rtsp.max_publishers_per_ip` (oxrtc only): publications one address
    /// holds at once; `None` is the registry's default (16).
    pub max_per_address: Option<usize>,
    /// `rtsp.override_publisher` (MediaMTX's `overridePublisher`, default
    /// `true`): a client that publishes into a stream that has a publisher
    /// replaces it; `false` refuses the newcomer.
    pub override_publisher: bool,
}

impl Default for RtspPublish {
    fn default() -> Self {
        Self {
            policy: PublishPolicy::Off,
            username: None,
            password: None,
            max_publishers: None,
            max_per_address: None,
            override_publisher: true,
        }
    }
}

impl std::fmt::Debug for RtspPublish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtspPublish")
            .field("policy", &self.policy)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<set>"))
            .field("max_publishers", &self.max_publishers)
            .field("max_per_address", &self.max_per_address)
            .field("override_publisher", &self.override_publisher)
            .finish()
    }
}

impl RtspPublish {
    /// The credential a publisher gives: its own, else the readers'.
    pub fn credential<'a>(&'a self, rtsp: &'a RtspSection) -> Option<(&'a str, &'a str)> {
        match (&self.username, &self.password, &rtsp.username, &rtsp.password) {
            (Some(user), Some(password), _, _) | (None, None, Some(user), Some(password)) => Some((user, password)),
            _ => None,
        }
    }
}

/// Reads one `rtsp.<key>` of this group; `false` when it is not one.
pub(super) fn key(publish: &mut RtspPublish, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "publish" => {
            publish.policy = match value {
                Value::Null => PublishPolicy::Off,
                // `false` as a YAML bool is `off`: the unquoted word users write.
                Value::Bool(false) => PublishPolicy::Off,
                Value::String(text) => text.parse().map_err(|_| invalid(path, "off, streams or any"))?,
                _ => return Err(invalid(path, "off, streams or any")),
            }
        }
        "publish_username" => publish.username = optional(value, path)?,
        "publish_password" => publish.password = optional(value, path)?,
        "max_publishers" => publish.max_publishers = bounded(value, path, MAX_PUBLISHERS)?,
        "max_publishers_per_ip" => publish.max_per_address = bounded(value, path, MAX_PUBLISHERS)?,
        "override_publisher" => {
            publish.override_publisher = match value {
                Value::Bool(b) => *b,
                Value::Null => true,
                _ => return Err(invalid(path, "true or false")),
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// What a file's publish group must agree on: both halves of a credential,
/// and the rules of the readers' credential for it.
pub(super) fn agrees(rtsp: &RtspSection) -> Result<(), ConfigError> {
    let publish = &rtsp.publish;
    match (&publish.username, &publish.password) {
        (None, None) => {}
        (Some(user), Some(password)) => {
            if user.contains(':') {
                return Err(ConfigError::Invalid(
                    "rtsp.publish_username: a ':' cannot be in it (HTTP Basic cannot carry one)".into(),
                ));
            }
            if user.len() > super::MAX_RTSP_CREDENTIAL_BYTES || password.len() > super::MAX_RTSP_CREDENTIAL_BYTES {
                return Err(ConfigError::Invalid(format!(
                    "rtsp.publish_username and rtsp.publish_password: at most {} bytes each",
                    super::MAX_RTSP_CREDENTIAL_BYTES
                )));
            }
        }
        (Some(_), None) => {
            return Err(ConfigError::Invalid("rtsp.publish_username is set without rtsp.publish_password".into()));
        }
        (None, Some(_)) => {
            return Err(ConfigError::Invalid("rtsp.publish_password is set without rtsp.publish_username".into()));
        }
    }
    if let (Some(per), Some(all)) = (publish.max_per_address, publish.max_publishers)
        && per > all
    {
        return Err(ConfigError::Invalid(
            "rtsp.max_publishers_per_ip is above rtsp.max_publishers: no address could use it".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "rtsp_publish_tests.rs"]
mod tests;
