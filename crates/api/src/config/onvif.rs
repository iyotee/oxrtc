//! `onvif:` (F18 OVC1, OVC3, D199): oxrtc as an ONVIF device - who it says it
//! is, how its callers authenticate, and whether it has a listener of its own.
//!
//! go2rtc 1.9.15 has no such section: its `/onvif/` answers behind the API's
//! credential, says `127.0.0.1:1984` (its `Host`) as its serial number, and
//! has no key for any of this. MediaMTX 1.21.3 has no ONVIF at all. The
//! keys of the camera side (`onvif.client.*`, `onvif.discovery.*`) join this
//! section in their own steps.

use serde_norway::Value;

use super::ConfigError;
use super::yaml::{invalid, optional, string_list};

/// The longest text a key of this section takes.
pub const MAX_ONVIF_TEXT: usize = 256;
/// The most `onvif.scopes`.
pub const MAX_ONVIF_SCOPES: usize = 32;

/// `onvif:`; `None` is the default of each key.
#[derive(Clone, PartialEq, Eq)]
pub struct OnvifSection {
    /// `onvif.enabled`: the device on `/onvif/`; unset serves it when there is
    /// a credential to guard it with, `true` refuses to start without one.
    pub enabled: Option<bool>,
    /// `onvif.listen`: an address of its own for the device, besides the API's.
    pub listen: Option<String>,
    /// `onvif.username`: the device's user, else `api.username`.
    pub username: Option<String>,
    /// `onvif.password`: its password, else `api.password`.
    pub password: Option<String>,
    /// `onvif.allow_password_text`: WS-Security `PasswordText` is accepted.
    pub allow_password_text: bool,
    /// `onvif.manufacturer`.
    pub manufacturer: Option<String>,
    /// `onvif.model`.
    pub model: Option<String>,
    /// `onvif.serial`: a serial that does not change with the address.
    pub serial: Option<String>,
    /// `onvif.name`: the name scope.
    pub name: Option<String>,
    /// `onvif.location`: the location scope.
    pub location: Option<String>,
    /// `onvif.host`: the host the services are advertised under.
    pub host: Option<String>,
    /// `onvif.scopes`: scopes the operator adds.
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for OnvifSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnvifSection")
            .field("enabled", &self.enabled)
            .field("listen", &self.listen)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("allow_password_text", &self.allow_password_text)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Default for OnvifSection {
    fn default() -> Self {
        Self {
            enabled: None,
            listen: None,
            username: None,
            password: None,
            allow_password_text: true,
            manufacturer: None,
            model: None,
            serial: None,
            name: None,
            location: None,
            host: None,
            scopes: Vec::new(),
        }
    }
}

/// Every key of `onvif:`, in the order the documents list them.
pub const ONVIF_KEYS: [&str; 12] = [
    "enabled",
    "listen",
    "username",
    "password",
    "allow_password_text",
    "manufacturer",
    "model",
    "serial",
    "name",
    "location",
    "host",
    "scopes",
];

fn flag(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

fn text(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    let text = optional(value, path)?;
    match text {
        Some(t) if t.chars().count() > MAX_ONVIF_TEXT => {
            Err(invalid(path, &format!("at most {MAX_ONVIF_TEXT} characters")))
        }
        other => Ok(other),
    }
}

/// Reads `onvif.<key>` into `onvif`; whether it is one of its keys.
pub(super) fn key(onvif: &mut OnvifSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "enabled" => onvif.enabled = flag(value, path)?,
        "listen" => onvif.listen = optional(value, path)?,
        "username" => onvif.username = text(value, path)?,
        "password" => onvif.password = text(value, path)?,
        "allow_password_text" => onvif.allow_password_text = flag(value, path)?.unwrap_or(true),
        "manufacturer" => onvif.manufacturer = text(value, path)?,
        "model" => onvif.model = text(value, path)?,
        "serial" => onvif.serial = text(value, path)?,
        "name" => onvif.name = text(value, path)?,
        "location" => onvif.location = text(value, path)?,
        "host" => onvif.host = text(value, path)?,
        "scopes" => {
            let scopes = string_list(value, path)?;
            if scopes.len() > MAX_ONVIF_SCOPES {
                return Err(invalid(path, &format!("at most {MAX_ONVIF_SCOPES} scopes")));
            }
            if scopes.iter().any(|s| s.chars().count() > MAX_ONVIF_TEXT) {
                return Err(invalid(path, &format!("scopes of at most {MAX_ONVIF_TEXT} characters")));
            }
            onvif.scopes = scopes;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

impl OnvifSection {
    /// Both halves of the credential or none; a user name HTTP Basic can
    /// carry (no `:`). Values are never echoed.
    pub(super) fn check(&self) -> Result<(), ConfigError> {
        match (&self.username, &self.password) {
            (Some(user), Some(_)) if user.contains(':') => {
                Err(ConfigError::Invalid("onvif.username: must not contain ':' (HTTP Basic cannot carry it)".into()))
            }
            (Some(_), Some(_)) | (None, None) => Ok(()),
            _ => Err(ConfigError::Invalid("onvif.username and onvif.password go together".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(yaml: &str) -> Result<OnvifSection, ConfigError> {
        super::super::parse(yaml).map(|(config, _)| config.onvif)
    }

    #[test]
    fn nothing_set_is_the_defaults() {
        let o = parsed("api:\n  listen: ':1984'\n").unwrap();
        assert_eq!(o, OnvifSection::default());
        assert!(o.allow_password_text);
        assert_eq!(o.enabled, None);
    }

    #[test]
    fn every_key_is_read() {
        let o = parsed(
            "onvif:\n  enabled: true\n  listen: ':8081'\n  username: u\n  password: p\n  allow_password_text: false\n  \
             manufacturer: M\n  model: X\n  serial: S1\n  name: Front\n  location: Porch\n  host: nvr.lan\n  \
             scopes: [onvif://www.onvif.org/location/a, b]\n",
        )
        .unwrap();
        assert_eq!(o.enabled, Some(true));
        assert_eq!(o.listen.as_deref(), Some(":8081"));
        assert_eq!((o.username.as_deref(), o.password.as_deref()), (Some("u"), Some("p")));
        assert!(!o.allow_password_text);
        assert_eq!(o.manufacturer.as_deref(), Some("M"));
        assert_eq!(o.serial.as_deref(), Some("S1"));
        assert_eq!(o.host.as_deref(), Some("nvr.lan"));
        assert_eq!(o.scopes.len(), 2);
    }

    #[test]
    fn the_credential_goes_in_pairs_and_a_user_has_no_colon() {
        assert!(parsed("onvif:\n  username: u\n").is_err());
        assert!(parsed("onvif:\n  password: p\n").is_err());
        assert!(parsed("onvif:\n  username: 'a:b'\n  password: p\n").is_err());
        assert!(parsed("onvif:\n  username: u\n  password: p\n").is_ok());
    }

    #[test]
    fn a_value_of_the_wrong_shape_names_its_key() {
        for (yaml, key) in [
            ("onvif:\n  enabled: maybe\n", "onvif.enabled"),
            ("onvif:\n  allow_password_text: 3\n", "onvif.allow_password_text"),
            ("onvif:\n  name: [a]\n", "onvif.name"),
            ("onvif:\n  scopes: [[a]]\n", "onvif.scopes"),
        ] {
            let error = parsed(yaml).unwrap_err().to_string();
            assert!(error.contains(key), "{yaml}: {error}");
        }
        let long = "x".repeat(MAX_ONVIF_TEXT + 1);
        assert!(parsed(&format!("onvif:\n  name: {long}\n")).is_err());
        let many = vec!["s"; MAX_ONVIF_SCOPES + 1].join(", ");
        assert!(parsed(&format!("onvif:\n  scopes: [{many}]\n")).is_err());
    }

    #[test]
    fn an_unknown_key_is_a_warning_not_an_error() {
        let (_, warnings) = super::super::parse("onvif:\n  nothing: 1\n").unwrap();
        assert!(warnings.iter().any(|w| w.contains("onvif.nothing")), "{warnings:?}");
    }
}
