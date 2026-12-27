//! The contract a vendor cloud's rotating credentials (an OAuth refresh
//! token, a session value, an access token) are kept by: get and put, by
//! namespace (the vendor's own configuration section, `ring`, `wyze`,
//! `xiaomi`...) and key (`refresh_token`, `access_token`...), so that a
//! vendor driver needs no I/O of its own and no file format to agree on.
//!
//! This is `C-ACCT` (`docs/plans/handoff-2026-11-15/oxrtc-programme/
//! PLAN-F28-VENDORS.md`, step cld1; recorded as D89 in `docs/DECISIONS.md`).
//! The plan names this trait's home `crates/core/src/secrets.rs`; that file
//! already holds an unrelated contract (hiding an RTMP stream key in a log
//! line, [`crate::secrets::scrub`]) added after the plan was written, so this
//! lives in its own file instead of conflating two different kinds of
//! "secret" — one data in flight that must never be printed, the other a
//! value a vendor driver must be able to read back. Noted in
//! `docs/ROADMAP.md` against cld1.
//!
//! No implementation lives here: `apps/oxrtc` implements [`TokenStore`] over
//! the configuration file when `api.allow_config_write` allows it, and keeps
//! the value in memory only, lost at restart, otherwise — [`put`]
//! (`TokenStore::put`) still succeeds either way (a driver's rotation is not
//! a failure), [`TokenStoreError::NotPersisted`] only says that a restart
//! will ask the vendor to log in again, logged once by the caller.
//! [`MemoryTokenStore`] is the trivial always-available case, used where no
//! file backs the server at all.
//!
//! [`put`]: TokenStore::put

use std::collections::HashMap;
use std::sync::Mutex;

use crate::driver::BoxFuture;

/// Why a [`TokenStore::put`] did not reach disk. The value is still held in
/// memory for the life of the process; only persistence across a restart is
/// refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenStoreError {
    /// `api.allow_config_write` is off, or the server does not run from a
    /// configuration file: nothing is written to disk.
    #[error("not persisted: the server does not write its configuration file")]
    NotPersisted,
}

/// Where a vendor cloud's rotating credentials are kept, by namespace (a
/// vendor's configuration section, e.g. `"ring"`) and key (e.g.
/// `"refresh_token"`). No method here does network or codec work; a vendor
/// driver's own retry and backoff around a failed refresh are its own
/// concern, not the store's.
pub trait TokenStore: Send + Sync {
    /// The value last [`put`](TokenStore::put) under `namespace`/`key`, or
    /// `None` when there is none (first run, or a value that was never
    /// persisted and the process that held it has since restarted).
    fn get<'a>(&'a self, namespace: &'a str, key: &'a str) -> BoxFuture<'a, Option<String>>;

    /// Stores `value` under `namespace`/`key`, replacing any value already
    /// there. `Err(NotPersisted)` means only that it will not survive a
    /// restart — the value is held in memory regardless, and `get` returns
    /// it within this process.
    fn put<'a>(&'a self, namespace: &'a str, key: &'a str, value: String)
    -> BoxFuture<'a, Result<(), TokenStoreError>>;
}

/// The trivial, always-available [`TokenStore`]: a map kept in memory,
/// nothing written to disk, [`TokenStoreError`] never returned. Used by this
/// crate's tests and by a vendor driver run without a configuration file of
/// its own.
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    values: Mutex<HashMap<(String, String), String>>,
}

impl MemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl TokenStore for MemoryTokenStore {
    fn get<'a>(&'a self, namespace: &'a str, key: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let values = self.values.lock().unwrap_or_else(|e| e.into_inner());
            values.get(&(namespace.to_owned(), key.to_owned())).cloned()
        })
    }

    fn put<'a>(
        &'a self,
        namespace: &'a str,
        key: &'a str,
        value: String,
    ) -> BoxFuture<'a, Result<(), TokenStoreError>> {
        Box::pin(async move {
            let mut values = self.values.lock().unwrap_or_else(|e| e.into_inner());
            values.insert((namespace.to_owned(), key.to_owned()), value);
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "token_store_tests.rs"]
mod tests;
