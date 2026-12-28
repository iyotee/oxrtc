//! The `hass:` scheme's wiring (N-HASS, HASAPI1 and 2): the configuration's `hass:`
//! section turned into the client's settings, the token and the extra roots
//! read from their files, and the factory registered under the scheme.
//!
//! An error names the key and never the value or the path of a secret.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_api::config::HassSection;
use oxrtc_core::{PeerConnector, Secret};
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::index::HassIndex;
use oxrtc_hass::modes::webrtc::Peers;
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{DEFAULT_REFRESH, DEFAULT_SUPERVISOR_URL, Instance, Settings, Supervisor};
use oxrtc_hass::token::TokenSource;
use oxrtc_webrtc::source::PullDefaults;

/// The most a token or a root file may hold.
const MAX_FILE_BYTES: u64 = 1 << 20;

fn read(path: &str, key: &str) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(Path::new(path)).map_err(|e| format!("{key}: cannot be read ({})", e.kind()))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_FILE_BYTES + 1), &mut bytes)
        .map_err(|e| format!("{key}: cannot be read ({})", e.kind()))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("{key}: the file is larger than {MAX_FILE_BYTES} bytes"));
    }
    Ok(bytes)
}

/// The environment variable the Supervisor gives an add-on its token in.
pub const SUPERVISOR_TOKEN_ENV: &str = "SUPERVISOR_TOKEN";

/// The client's settings from the file's `hass:` section and the process's environment.
pub fn settings(section: &HassSection) -> Result<Settings, String> {
    settings_with(section, &|name| std::env::var(name).ok())
}

/// [`settings`] over a given environment (`env` answers a variable's value).
///
/// The Supervisor's proxy is used for `hass:<name>` when `hass.supervisor` is
/// true, or when `SUPERVISOR_TOKEN` is set and there is no `hass.url` (an
/// add-on); `hass://supervisor` sources can use it whenever it has a token.
pub fn settings_with(section: &HassSection, env: &dyn Fn(&str) -> Option<String>) -> Result<Settings, String> {
    let defaults = Settings::default();
    let written = match (&section.token, &section.token_file) {
        (Some(_), Some(_)) => return Err("hass.token and hass.token_file exclude each other".to_owned()),
        (Some(token), None) => Some(TokenSource::from(token.clone())),
        (None, Some(path)) => {
            let source = TokenSource::file(path);
            // A missing or empty file is a mistake to hear about at start; it is read again at each connection.
            source.read().map_err(|e| e.to_string())?;
            Some(source)
        }
        (None, None) => None,
    };
    let from_env = env(SUPERVISOR_TOKEN_ENV)
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    let asked = section.supervisor.unwrap_or(false);
    if asked && section.url.is_some() {
        return Err("hass.supervisor and hass.url exclude each other".to_owned());
    }
    let supervisor_first = asked || (section.url.is_none() && from_env.is_some() && section.supervisor != Some(false));
    let (instance, supervisor) = if supervisor_first {
        let token = match (&written, from_env) {
            (Some(own), _) => own.clone(),
            (None, Some(env)) => TokenSource::from(Secret::new(env)),
            (None, None) => {
                return Err(format!(
                    "hass.supervisor needs {SUPERVISOR_TOKEN_ENV} (the Supervisor sets it for an add-on) or hass.token"
                ));
            }
        };
        let url = section.supervisor_url.clone().unwrap_or_else(|| DEFAULT_SUPERVISOR_URL.to_owned());
        (None, Some(Supervisor { url, token }))
    } else {
        let instance = match (&section.url, written) {
            (Some(url), Some(token)) => Some(Instance { url: url.clone(), token }),
            (None, None) => None,
            (Some(_), None) => return Err("hass.url needs hass.token or hass.token_file".to_owned()),
            (None, Some(_)) => return Err("hass.token needs hass.url".to_owned()),
        };
        // `hass://supervisor` sources work whenever the Supervisor's token is there.
        let supervisor = (section.supervisor != Some(false))
            .then(|| {
                from_env.map(|t| Supervisor {
                    url: section.supervisor_url.clone().unwrap_or_else(|| DEFAULT_SUPERVISOR_URL.to_owned()),
                    token: TokenSource::from(Secret::new(t)),
                })
            })
            .flatten();
        (instance, supervisor)
    };
    let extra_roots = match &section.ca_file {
        Some(path) => oxrtc_net::pem_roots(&read(path, "hass.ca_file")?).map_err(|e| format!("hass.ca_file: {e}"))?,
        None => Vec::new(),
    };
    let ms = |v: Option<usize>, default: Duration| {
        v.map_or(default, |v| Duration::from_millis(u64::try_from(v).unwrap_or(u64::MAX)))
    };
    Ok(Settings {
        instance,
        supervisor,
        supervisor_first,
        verify: section.verify.unwrap_or(true),
        extra_roots,
        auth_attempts: section.auth_attempts.map_or(defaults.auth_attempts, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        max_connections: section.max_connections.unwrap_or(defaults.max_connections),
        max_sessions: section.max_sessions.unwrap_or(defaults.max_sessions),
        connect_timeout: ms(section.connect_timeout_ms, defaults.connect_timeout),
        command_timeout: ms(section.command_timeout_ms, defaults.command_timeout),
        max_message: section.max_message_mib.map_or(defaults.max_message, |m| m.saturating_mul(1 << 20)),
        ..defaults
    })
}

/// The factory of the `hass` scheme, over a pool of its own. With `hass.config`
/// (or `hass.entities`) the names of Home Assistant's files are served first
/// from an index that follows the files every `hass.refresh_s` and at each
/// dial (HASIMP2).
pub fn factory(
    section: &HassSection,
    connector: Arc<dyn PeerConnector>,
    defaults: PullDefaults,
) -> Result<Arc<HassFactory>, String> {
    let settings = settings(section)?;
    if !settings.verify {
        tracing::warn!("hass.verify is false: the certificate of an https Home Assistant is not checked");
    }
    // The WebRTC mode reads on the same client engine as the pulled sources and
    // starts from their defaults: `webrtc.ice_servers`, the address filters and
    // the timeouts, so a `PUT /api/webrtc/ice` reaches the next session.
    let peers = Peers { connector, defaults: Arc::new(move || defaults.get()) };
    let factory = HassFactory::new(Pool::new(settings)).with_peers(peers);
    if section.config.is_none() && section.entities.is_empty() {
        return Ok(Arc::new(factory));
    }
    let dir = section.config.as_deref().map(Path::new);
    let index = HassIndex::open(dir, &section.entities)?;
    let every =
        section.refresh_s.map_or(DEFAULT_REFRESH, |secs| Duration::from_secs(u64::try_from(secs).unwrap_or(u64::MAX)));
    // One task per index; it ends with the index. Outside a runtime (a test of the
    // wiring) there is none, and each dial reads the files itself.
    drop(index.follow(every));
    Ok(Arc::new(factory.with_files(index)))
}

#[cfg(test)]
#[path = "hass_tests.rs"]
mod tests;
