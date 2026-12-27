//! `playback:` (F19): MediaMTX 1.21.3's playback server (`playback`,
//! `playbackAddress`, its encryption, `playbackAllowOrigins` and
//! `playbackTrustedProxies`) and the bounds of oxrtc's recording routes.
//! go2rtc 1.9.15 records nothing and has no such section.

use oxrtc_net::TrustedProxies;
use serde_norway::Value;

use super::yaml::{bounded, count, optional};
use super::{Config, ConfigError, TlsSettings};
use crate::{OriginPolicy, PlaybackLimits};

/// Largest `playback.max_entries`.
pub const MAX_PLAYBACK_ENTRIES: usize = 1_000_000;
/// Largest `playback.max_duration_seconds`: a year.
pub const MAX_PLAYBACK_DURATION_SECONDS: usize = 31_536_000;

/// `playback:`; `None` is the server's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackSection {
    /// `playback.listen`: where `/list` and `/get` are served on their own;
    /// none (the default): only under `/api/recordings`.
    pub listen: Option<String>,
    /// `playback.tls_listen`, `tls_cert`, `tls_key`: the same over HTTPS.
    pub tls: TlsSettings,
    /// `playback.origin`: the pages of other origins let read that listener's
    /// answers, as `api.origin` writes them (D59); none by default (MediaMTX:
    /// every page).
    pub origin: OriginPolicy,
    /// `playback.trusted_proxies`: the peers whose `X-Forwarded-For` and
    /// `X-Forwarded-Proto` are believed on that listener.
    pub trusted_proxies: TrustedProxies,
    /// `playback.max_responses`: recordings being sent at once.
    pub max_responses: Option<usize>,
    /// `playback.max_responses_per_ip`: of them, to one address.
    pub max_responses_per_ip: Option<usize>,
    /// `playback.max_entries`: most entries of a `list`.
    pub max_entries: Option<usize>,
    /// `playback.max_duration_seconds`: the longest `duration` of one `get`.
    pub max_duration_seconds: Option<usize>,
}

impl Default for PlaybackSection {
    fn default() -> Self {
        Self {
            listen: None,
            tls: TlsSettings::default(),
            origin: OriginPolicy::SameHost,
            trusted_proxies: TrustedProxies::default(),
            max_responses: None,
            max_responses_per_ip: None,
            max_entries: None,
            max_duration_seconds: None,
        }
    }
}

impl PlaybackSection {
    /// The bounds the server runs with: each key over its default.
    pub fn limits(&self) -> PlaybackLimits {
        let defaults = PlaybackLimits::default();
        let seconds = |s: usize| std::time::Duration::from_secs(u64::try_from(s).unwrap_or(u64::MAX));
        PlaybackLimits {
            max_responses: self.max_responses.unwrap_or(defaults.max_responses),
            max_responses_per_ip: self.max_responses_per_ip.unwrap_or(defaults.max_responses_per_ip),
            max_entries: self.max_entries.unwrap_or(defaults.max_entries),
            max_duration: self.max_duration_seconds.map_or(defaults.max_duration, seconds),
        }
    }

    /// Whether the section asks for a listener of its own.
    pub fn listens(&self) -> bool {
        self.listen.is_some() || self.tls.listen.is_some()
    }

    /// A listener of recordings is never open to everyone: it needs the
    /// API's credential, which `api.allow_unauthenticated` does not give.
    pub fn check(config: &Config) -> Result<(), ConfigError> {
        let api = &config.api;
        let credential = api.token.is_some() || (api.username.is_some() && api.password.is_some());
        if config.playback.listens() && !credential {
            return Err(ConfigError::Invalid(
                "playback.listen needs api.username/api.password or api.token: recordings are never served to everyone"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// Reads `playback.<key>` into `playback`; whether it is one of its keys.
pub(super) fn key(playback: &mut PlaybackSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "listen" => playback.listen = optional(value, path)?,
        "tls_listen" => playback.tls.listen = optional(value, path)?,
        "tls_cert" => playback.tls.cert = optional(value, path)?,
        "tls_key" => playback.tls.key = optional(value, path)?,
        "origin" => playback.origin = super::origins::origin(value, path)?,
        "trusted_proxies" => playback.trusted_proxies = super::edge::trusted_proxies(value, path)?,
        "max_responses" => playback.max_responses = count(value, path)?,
        "max_responses_per_ip" => playback.max_responses_per_ip = count(value, path)?,
        "max_entries" => playback.max_entries = bounded(value, path, MAX_PLAYBACK_ENTRIES)?,
        "max_duration_seconds" => {
            playback.max_duration_seconds = bounded(value, path, MAX_PLAYBACK_DURATION_SECONDS)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse, validate};

    #[test]
    fn an_empty_section_is_the_servers_default() {
        assert_eq!(PlaybackSection::default().limits(), PlaybackLimits::default());
        assert!(!PlaybackSection::default().listens());
    }

    #[test]
    fn each_key_is_read() {
        let (config, warnings) = parse(
            "playback:\n  listen: ':9996'\n  origin: ['http://ha.lan:8123']\n  trusted_proxies: [10.0.0.0/8]\n  \
             max_responses: 3\n  max_responses_per_ip: 2\n  max_entries: 7\n  max_duration_seconds: 60\n",
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert!(warnings.is_empty(), "{warnings:?}");
        let playback = config.playback;
        assert_eq!(playback.listen.as_deref(), Some(":9996"));
        assert!(matches!(playback.origin, OriginPolicy::Listed(_)));
        assert!(!playback.trusted_proxies.is_empty());
        let limits = playback.limits();
        assert_eq!((limits.max_responses, limits.max_responses_per_ip, limits.max_entries), (3, 2, 7));
        assert_eq!(limits.max_duration.as_secs(), 60);
    }

    #[test]
    fn a_listener_without_a_credential_is_refused() {
        let open = "api: {allow_unauthenticated: true}\n";
        assert!(validate(open).is_ok());
        for listen in ["playback: {listen: ':9996'}\n", "playback: {tls_listen: ':9996'}\n"] {
            let error = validate(&format!("{open}{listen}")).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(error.contains("playback.listen needs"), "{error}");
            assert!(validate(&format!("api: {{token: t}}\n{listen}")).is_ok());
            assert!(validate(&format!("api: {{username: u, password: p}}\n{listen}")).is_ok());
        }
    }

    #[test]
    fn a_bad_value_names_its_key() {
        for text in ["playback: {max_entries: 0}", "playback: {max_responses: x}", "playback: {origin: 'http://a/b'}"] {
            let error = parse(text).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(error.contains("playback."), "{text}: {error}");
        }
    }
}
