//! The `hass:` scheme's wiring (N-HASS, HASAPI1): the configuration's `hass:`
//! section turned into the client's settings, the token and the extra roots
//! read from their files, and the factory registered under the scheme.
//!
//! An error names the key and never the value or the path of a secret.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_api::config::HassSection;
use oxrtc_core::Secret;
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{Instance, Settings};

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

/// The client's settings from the file's `hass:` section.
pub fn settings(section: &HassSection) -> Result<Settings, String> {
    let defaults = Settings::default();
    let token = match (&section.token, &section.token_file) {
        (Some(_), Some(_)) => return Err("hass.token and hass.token_file exclude each other".to_owned()),
        (Some(token), None) => Some(token.clone()),
        (None, Some(path)) => {
            let text = String::from_utf8(read(path, "hass.token_file")?)
                .map_err(|_| "hass.token_file: not UTF-8 text".to_owned())?;
            let text = text.trim();
            if text.is_empty() || text.chars().any(char::is_control) {
                return Err("hass.token_file: holds no token".to_owned());
            }
            Some(Secret::new(text))
        }
        (None, None) => None,
    };
    let instance = match (&section.url, token) {
        (Some(url), Some(token)) => Some(Instance { url: url.clone(), token }),
        (None, None) => None,
        (Some(_), None) => return Err("hass.url needs hass.token or hass.token_file".to_owned()),
        (None, Some(_)) => return Err("hass.token needs hass.url".to_owned()),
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
        supervisor: section.supervisor.unwrap_or(false),
        verify: section.verify.unwrap_or(true),
        extra_roots,
        max_connections: section.max_connections.unwrap_or(defaults.max_connections),
        max_sessions: section.max_sessions.unwrap_or(defaults.max_sessions),
        connect_timeout: ms(section.connect_timeout_ms, defaults.connect_timeout),
        command_timeout: ms(section.command_timeout_ms, defaults.command_timeout),
        max_message: section.max_message_mib.map_or(defaults.max_message, |m| m.saturating_mul(1 << 20)),
        ..defaults
    })
}

/// The factory of the `hass` scheme, over a pool of its own.
pub fn factory(section: &HassSection) -> Result<Arc<HassFactory>, String> {
    let settings = settings(section)?;
    if settings.supervisor {
        tracing::warn!(
            "hass.supervisor is read; the Supervisor proxy is not served yet, so hass:// sources use hass.url"
        );
    }
    Ok(Arc::new(HassFactory::new(Pool::new(settings))))
}

#[cfg(test)]
#[path = "hass_tests.rs"]
mod tests;
