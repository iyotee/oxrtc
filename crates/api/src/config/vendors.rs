//! `vendors:` (oxrtc only): a cloud vendor's API base URL, by the vendor's
//! own name (`ring`, `wyze`, `xiaomi`...).
//!
//! This is `C-ENDPOINT` (`docs/plans/handoff-2026-11-15/oxrtc-programme/
//! PLAN-F28-VENDORS.md`, step cld1, D89): the *only* place a vendor driver
//! reads its API host override from. A source's own URL (`ring:?...`) never
//! carries one — an account's stored token (kept by
//! `oxrtc_core::token_store`) must never be sent to a host an API caller
//! named on the fly by giving a source a different one than the file's.
//! go2rtc 1.9.15 and MediaMTX 1.21.3 have no such section: a vendor's host is
//! a constant in each (`pkg/ring/api.go`'s `ringUrl`...).

use std::collections::BTreeMap;

use serde_norway::Value;

use super::ConfigError;
use super::yaml::optional;

/// The top-level sections the vendor drivers keep their account values under
/// (a rotated token, a user id's token: `crate::TokenStore` namespaces, `wyze:`
/// and `xiaomi:` as go2rtc names them). Each is accepted silently on start: a
/// section the server itself wrote must not be reported as an unknown key at
/// every start. A vendor crate that takes a namespace adds its name here.
pub const VENDOR_SECTIONS: [&str; 5] = ["ring", "nest", "yandex", "wyze", "xiaomi"];

/// Longest `vendors.<name>.base_url` accepted.
const MAX_BASE_URL: usize = 2048;

/// `vendors:`, one entry per vendor name the file names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VendorsSection {
    entries: BTreeMap<String, VendorConfig>,
}

/// One vendor's `vendors.<name>:`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VendorConfig {
    /// `vendors.<name>.base_url`: overrides the driver's built-in default
    /// API host. `None` leaves the default.
    pub base_url: Option<String>,
}

impl VendorsSection {
    /// `vendors.<name>.base_url`, or `None` when the vendor has no section or
    /// no override there: the driver's own built-in default applies.
    pub fn base_url(&self, name: &str) -> Option<&str> {
        self.entries.get(name).and_then(|vendor| vendor.base_url.as_deref())
    }

    pub(super) fn insert(&mut self, name: String, vendor: VendorConfig) {
        self.entries.insert(name, vendor);
    }
}

/// Reads one key of `vendors.<name>.*`; whether it was one of this vendor's
/// keys.
pub(super) fn key(vendor: &mut VendorConfig, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "base_url" => {
            vendor.base_url = optional(value, path)?;
            if let Some(url) = &vendor.base_url {
                check_base_url(url, path)?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `url` is an `http://` or `https://` address with a host, in one piece.
/// Never quotes the value (it may carry a staging host's own credentials).
fn check_base_url(url: &str, path: &str) -> Result<(), ConfigError> {
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        url.get(..scheme.len()).filter(|head| head.eq_ignore_ascii_case(scheme)).and_then(|_| url.get(scheme.len()..))
    });
    let host_ok = rest.is_some_and(|rest| !rest.starts_with(['/', '?', '#', ':']) && !rest.is_empty());
    if !host_ok || url.len() > MAX_BASE_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ConfigError::Invalid(format!(
            "{path}: expected an http:// or https:// URL with a host, at most {MAX_BASE_URL} bytes, in one piece"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    #[test]
    fn a_vendor_s_base_url_is_read_by_its_name() {
        let (config, warnings) = parse("vendors:\n  ring:\n    base_url: https://api.ring.test\n").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.vendors.base_url("ring"), Some("https://api.ring.test"));
    }

    #[test]
    fn a_vendor_with_no_section_or_no_override_has_none() {
        let (config, _) = parse("vendors:\n  ring: {}\n").unwrap();
        assert_eq!(config.vendors.base_url("ring"), None);
        assert_eq!(config.vendors.base_url("xiaomi"), None);
        let (config, _) = parse("").unwrap();
        assert_eq!(config.vendors.base_url("ring"), None);
    }

    #[test]
    fn every_vendor_is_read_on_its_own_name() {
        let (config, warnings) =
            parse("vendors:\n  ring:\n    base_url: https://a.example\n  xiaomi:\n    base_url: https://b.example\n")
                .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.vendors.base_url("ring"), Some("https://a.example"));
        assert_eq!(config.vendors.base_url("xiaomi"), Some("https://b.example"));
    }

    #[test]
    fn an_unknown_key_of_a_vendor_is_warned_about() {
        let (_, warnings) = parse("vendors:\n  ring:\n    nope: 1\n").unwrap();
        assert_eq!(warnings, ["unknown key vendors.ring.nope ignored"]);
    }

    #[test]
    fn a_base_url_that_is_not_an_http_address_is_refused_without_quoting_it() {
        for bad in [
            "ftp://secret-host.example",
            "secret-host.example",
            "https://",
            "https:///x",
            "http://secret-host a",
            "https://secret-host\\u0007y",
        ] {
            let error = parse(&format!("vendors:\n  ring:\n    base_url: \"{bad}\"\n")).unwrap_err().to_string();
            assert!(error.contains("vendors.ring.base_url"), "{bad:?}: {error}");
            assert!(!error.contains("secret-host"), "{error}");
        }
        let long = format!("https://{}", "a".repeat(2100));
        assert!(parse(&format!("vendors:\n  ring:\n    base_url: {long}\n")).is_err());
        assert!(parse("vendors:\n  ring:\n    base_url: HTTPS://API.example:8443/v1\n").is_ok());
    }

    #[test]
    fn the_sections_a_vendor_keeps_its_account_in_are_not_unknown_keys() {
        let (config, warnings) = parse("ring:\n  refresh_token: abc\nxiaomi:\n  \"1234\": V1:xyz\n").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.vendors.base_url("ring"), None);
        let (_, warnings) = parse("ringg:\n  a: 1\n").unwrap();
        assert_eq!(warnings, ["unknown key ringg ignored"]);
    }

    #[test]
    fn a_vendor_section_that_is_not_a_mapping_is_refused() {
        let error = parse("vendors:\n  ring: not-a-mapping\n").unwrap_err().to_string();
        assert!(error.contains("vendors.ring"), "{error}");
    }
}
