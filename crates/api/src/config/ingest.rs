//! `api.ingest_max_mbit`, `api.max_ingests`, `api.max_ingests_per_ip` (F14
//! TSOUT3): the bounds of `POST /api/stream.ts` and `POST /api/stream`, the
//! senders that push media into a stream over HTTP. Whether they answer at all
//! is `api.allow_ingest` ([`super::Permissions`]).
//!
//! go2rtc has no bound on them: any body is read at the pace the sender
//! writes it, for as long as it writes, whoever the sender is. MediaMTX has no
//! HTTP ingest.

use serde_norway::Value;

use super::ConfigError;
use super::timeouts::ranged;

/// The default of `api.ingest_max_mbit`: a camera's main stream is 2 to 8
/// Mbit/s, a studio feed tens of them, and 100 is what a 100 Mbit/s link
/// carries.
pub const DEFAULT_MAX_MBIT: usize = 100;
/// The largest `api.ingest_max_mbit` (10 Gbit/s).
pub const MAX_MAX_MBIT: usize = 10_000;
/// The default of `api.max_ingests`.
pub const DEFAULT_MAX_INGESTS: usize = 8;
/// The largest `api.max_ingests`.
pub const MAX_MAX_INGESTS: usize = 256;
/// The default of `api.max_ingests_per_ip`.
pub const DEFAULT_MAX_PER_IP: usize = 2;
/// The largest `api.max_ingests_per_ip`.
pub const MAX_MAX_PER_IP: usize = 64;

/// The bounds of the ingest routes; `None` is the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IngestSettings {
    /// `api.ingest_max_mbit`: the most a sender may write, in megabits a
    /// second; a sender above it is slowed (the connection's own flow
    /// control), not cut.
    pub max_mbit: Option<usize>,
    /// `api.max_ingests`: ingests at once, every address together.
    pub max_ingests: Option<usize>,
    /// `api.max_ingests_per_ip`: ingests one address keeps open.
    pub max_per_ip: Option<usize>,
}

impl IngestSettings {
    /// Bytes a second a sender may write.
    pub fn max_bytes_per_second(&self) -> u64 {
        self.max_mbit.unwrap_or(DEFAULT_MAX_MBIT) as u64 * 125_000
    }

    /// Ingests at once.
    pub fn total(&self) -> usize {
        self.max_ingests.unwrap_or(DEFAULT_MAX_INGESTS)
    }

    /// Ingests of one address.
    pub fn per_ip(&self) -> usize {
        self.max_per_ip.unwrap_or(DEFAULT_MAX_PER_IP)
    }
}

/// Reads `api.<key>` when it is one of the ingest bounds; whether it was.
pub(super) fn api_key(
    settings: &mut IngestSettings,
    key: &str,
    value: &Value,
    path: &str,
) -> Result<bool, ConfigError> {
    match key {
        "ingest_max_mbit" => settings.max_mbit = ranged(value, path, 1, MAX_MAX_MBIT)?,
        "max_ingests" => settings.max_ingests = ranged(value, path, 1, MAX_MAX_INGESTS)?,
        "max_ingests_per_ip" => settings.max_per_ip = ranged(value, path, 1, MAX_MAX_PER_IP)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(key: &str, text: &str) -> Result<IngestSettings, ConfigError> {
        let value: Value = serde_norway::from_str(text).unwrap();
        let mut settings = IngestSettings::default();
        assert!(api_key(&mut settings, key, &value, &format!("api.{key}"))?);
        Ok(settings)
    }

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let settings = IngestSettings::default();
        assert_eq!(settings.max_bytes_per_second(), 12_500_000);
        assert_eq!((settings.total(), settings.per_ip()), (8, 2));
    }

    #[test]
    fn each_key_is_read_and_bounded() {
        assert_eq!(read("ingest_max_mbit", "20").unwrap().max_bytes_per_second(), 2_500_000);
        assert_eq!(read("max_ingests", "3").unwrap().total(), 3);
        assert_eq!(read("max_ingests_per_ip", "1").unwrap().per_ip(), 1);
        assert!(read("ingest_max_mbit", "0").is_err());
        assert!(read("max_ingests", "257").is_err());
        assert!(read("max_ingests_per_ip", "\"two\"").is_err());
        assert_eq!(read("max_ingests", "null").unwrap(), IngestSettings::default());
    }

    #[test]
    fn a_key_of_another_kind_is_not_taken() {
        let mut settings = IngestSettings::default();
        assert!(!api_key(&mut settings, "allow_talk", &Value::Null, "api.allow_talk").unwrap());
    }
}
