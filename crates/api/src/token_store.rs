//! The binary's [`oxrtc_core::TokenStore`]: a vendor cloud's rotating
//! credential (an OAuth refresh token, a session value, an access token)
//! kept under its own top-level section of the configuration file (`wyze:`,
//! `xiaomi:`, `ring:`... as go2rtc names each), written with
//! [`crate::config_patch::patch_section_value`] - every other line kept as
//! it is - and, when that cannot be done in place (no file,
//! `api.allow_config_write` off, or the section is not a block map this can
//! edit), held in memory only for the life of the process
//! ([`TokenStoreError::NotPersisted`] says so; `get` still answers from
//! there).
//!
//! This is `C-ACCT` (`docs/plans/handoff-2026-11-15/oxrtc-programme/
//! PLAN-F28-VENDORS.md`, step cld1, D89). It never writes under `vendors:`
//! ([`crate::config::VendorsSection`], C-ENDPOINT): that section holds a
//! vendor's API host override, a different concern from its credentials.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_core::{BoxFuture, TokenStore, TokenStoreError};
use serde_norway::Value;

use crate::config::MAX_CONFIG_BYTES;

/// A top-level section this build already gives a meaning to. A vendor's own
/// namespace must never be one of these: writing under it would rewrite part
/// of the server's own configuration instead of a vendor's credentials.
const RESERVED_SECTIONS: [&str; 12] = [
    "api",
    "rtsp",
    "webrtc",
    "streams",
    "publish",
    "ffmpeg",
    "hls",
    "talk",
    "always_available",
    "sources",
    "vendors",
    "log",
];

/// The binary's [`TokenStore`]: reads and writes the configuration file's
/// own top-level section named `namespace`.
#[derive(Debug, Clone)]
pub struct FileTokenStore {
    /// The server's configuration file, when it has one.
    path: Option<PathBuf>,
    /// `api.allow_config_write`, as it was when the store was made.
    allow_write: bool,
    /// The running API's settings, when the store is the server's own: the
    /// permission is then read at each write, so a reload that turns
    /// `api.allow_config_write` off (or on) is the next write's (F22RL3).
    live: Option<crate::live::Live<crate::live::Settings>>,
    /// Held across a read-then-write so two values `put` at once never race
    /// each other onto the file.
    lock: Arc<Mutex<()>>,
    /// Every value `put`, whether or not it reached disk: `get` answers from
    /// here first, so a value survives within this process even when
    /// `allow_write` is off or there is no file.
    memory: Arc<Mutex<HashMap<(String, String), String>>>,
}

impl FileTokenStore {
    /// `path`: the server's own configuration file, when it was started with
    /// one. `allow_write`: `api.allow_config_write`.
    pub fn new(path: Option<PathBuf>, allow_write: bool) -> Self {
        Self::sharing(path, allow_write, Arc::default())
    }

    /// As [`FileTokenStore::new`], holding `lock` across every write: the
    /// lock the API's own `/api/config` and stream writes hold
    /// ([`crate::ApiState::token_store`]), so that a token written at the
    /// same moment as a stream is never lost to the other's read-modify-write.
    pub(crate) fn sharing(path: Option<PathBuf>, allow_write: bool, lock: Arc<Mutex<()>>) -> Self {
        Self { path, allow_write, live: None, lock, memory: Arc::new(Mutex::new(HashMap::new())) }
    }

    /// Reads `api.allow_config_write` from `live` at each write.
    pub(crate) fn following(mut self, live: crate::live::Live<crate::live::Settings>) -> Self {
        self.live = Some(live);
        self
    }

    /// Whether a write may reach the file now.
    fn may_write(&self) -> bool {
        self.live.as_ref().map_or(self.allow_write, |live| live.snapshot().permissions.config_write)
    }

    fn cached(&self, namespace: &str, key: &str) -> Option<String> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner).get(&(namespace.to_owned(), key.to_owned())).cloned()
    }

    fn read_from_file(&self, namespace: &str, key: &str) -> Option<String> {
        let path = self.path.clone()?;
        let bytes = std::fs::read(&path).ok()?;
        if bytes.len() > MAX_CONFIG_BYTES {
            return None;
        }
        let text = String::from_utf8(bytes).ok()?;
        let tree: Value = serde_norway::from_str(&text).ok()?;
        let Value::Mapping(section) = tree.get(namespace)? else { return None };
        section
            .iter()
            .find(|(k, _)| crate::config_patch::same_key(k, key))
            .and_then(|(_, v)| crate::config_patch::scalar_text(v))
    }
}

impl TokenStore for FileTokenStore {
    fn get<'a>(&'a self, namespace: &'a str, key: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            if let Some(cached) = self.cached(namespace, key) {
                return Some(cached);
            }
            let this = self.clone();
            let (namespace, key) = (namespace.to_owned(), key.to_owned());
            tokio::task::spawn_blocking(move || this.read_from_file(&namespace, &key)).await.ok().flatten()
        })
    }

    fn put<'a>(
        &'a self,
        namespace: &'a str,
        key: &'a str,
        value: String,
    ) -> BoxFuture<'a, Result<(), TokenStoreError>> {
        Box::pin(async move {
            self.memory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert((namespace.to_owned(), key.to_owned()), value.clone());
            if RESERVED_SECTIONS.contains(&namespace) {
                return Err(TokenStoreError::NotPersisted);
            }
            let Some(path) = self.path.clone().filter(|_| self.may_write()) else {
                return Err(TokenStoreError::NotPersisted);
            };
            let (namespace, key) = (namespace.to_owned(), key.to_owned());
            let lock = self.lock.clone();
            tokio::task::spawn_blocking(move || {
                let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
                crate::config_file::write_token(&path, &namespace, &key, &value)
            })
            .await
            .map_err(|_| TokenStoreError::NotPersisted)?
            .map_err(|_| TokenStoreError::NotPersisted)
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn temp_config(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, text).unwrap_or_else(|e| panic!("{e}"));
        (dir, path)
    }

    #[tokio::test]
    async fn a_value_put_is_written_to_the_file_and_read_back() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let store = FileTokenStore::new(Some(path.clone()), true);
        assert_eq!(store.put("wyze", "refresh_token", "r-1".into()).await, Ok(()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.contains("wyze:\n  refresh_token: \"r-1\"\n"), "{text}");
        assert_eq!(store.get("wyze", "refresh_token").await, Some("r-1".into()));
    }

    #[tokio::test]
    async fn a_value_survives_a_restart_because_it_was_written_to_the_file() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let first = FileTokenStore::new(Some(path.clone()), true);
        first.put("ring", "refresh_token", "r-1".into()).await.unwrap_or_else(|e| panic!("{e}"));
        // A fresh instance, as a restart would build: nothing of the first
        // one's memory carries over, only what reached the file.
        let second = FileTokenStore::new(Some(path.clone()), true);
        assert_eq!(second.get("ring", "refresh_token").await, Some("r-1".into()));
    }

    #[tokio::test]
    async fn a_value_not_persisted_still_reads_back_within_the_same_process() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let store = FileTokenStore::new(Some(path.clone()), false);
        assert_eq!(store.put("wyze", "refresh_token", "r-1".into()).await, Err(TokenStoreError::NotPersisted));
        assert_eq!(store.get("wyze", "refresh_token").await, Some("r-1".into()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!text.contains("wyze"), "{text}");
        // A fresh instance never sees it: it was never on disk.
        let restarted = FileTokenStore::new(Some(path), false);
        assert_eq!(restarted.get("wyze", "refresh_token").await, None);
    }

    #[tokio::test]
    async fn no_file_at_all_still_lets_a_driver_keep_working_in_memory() {
        let store = FileTokenStore::new(None, true);
        assert_eq!(store.put("ring", "refresh_token", "r-1".into()).await, Err(TokenStoreError::NotPersisted));
        assert_eq!(store.get("ring", "refresh_token").await, Some("r-1".into()));
    }

    #[tokio::test]
    async fn one_vendor_s_namespace_never_reads_back_as_another_s() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let store = FileTokenStore::new(Some(path), true);
        store.put("wyze", "refresh_token", "wyze-r".into()).await.unwrap_or_else(|e| panic!("{e}"));
        store.put("xiaomi", "refresh_token", "xiaomi-r".into()).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.get("wyze", "refresh_token").await, Some("wyze-r".into()));
        assert_eq!(store.get("xiaomi", "refresh_token").await, Some("xiaomi-r".into()));
    }

    // The guard is held across the awaits on purpose: that is the API holding
    // the file while a token write arrives.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_write_waits_for_the_lock_the_api_s_own_config_writes_hold() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let lock = Arc::new(Mutex::new(()));
        let store = FileTokenStore::sharing(Some(path.clone()), true, lock.clone());
        let held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let write = tokio::spawn(async move { store.put("ring", "refresh_token", "r-1".into()).await });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!write.is_finished(), "the write went ahead while the API held the file");
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), "api:\n  token: t\n");
        drop(held);
        assert_eq!(write.await.unwrap_or_else(|e| panic!("{e}")), Ok(()));
        assert!(std::fs::read_to_string(&path).unwrap_or_default().contains("r-1"));
    }

    #[tokio::test]
    async fn a_numeric_user_id_is_a_string_key_that_a_hand_written_number_key_also_answers() {
        // go2rtc's `xiaomi:` is keyed by a numeric user id, written bare by hand.
        let (_dir, path) = temp_config("# mine\nxiaomi:\n  1234567: V1:old\n");
        let store = FileTokenStore::new(Some(path.clone()), true);
        assert_eq!(store.get("xiaomi", "1234567").await, Some("V1:old".into()));
        assert_eq!(store.put("xiaomi", "1234567", "V1:new".into()).await, Ok(()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.starts_with("# mine\n"), "the comment survives: {text}");
        assert_eq!(text.matches("1234567").count(), 1, "{text}");
        let restarted = FileTokenStore::new(Some(path), true);
        assert_eq!(restarted.get("xiaomi", "1234567").await, Some("V1:new".into()));
    }

    #[tokio::test]
    async fn a_reserved_section_is_refused_and_never_written() {
        let (_dir, path) = temp_config("api:\n  token: t\n");
        let store = FileTokenStore::new(Some(path.clone()), true);
        for reserved in ["api", "streams", "vendors", "log"] {
            assert_eq!(store.put(reserved, "x", "y".into()).await, Err(TokenStoreError::NotPersisted));
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(text, "api:\n  token: t\n", "a reserved section must never be rewritten");
    }
}
