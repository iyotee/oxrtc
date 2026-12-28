//! One shared connection per Home Assistant instance, reference counted: every
//! `hass:` source of an instance leases the same WebSocket, the connection
//! opens with the first lease and closes [`Settings::idle_close`] (30 s) after
//! the last one is dropped. go2rtc opens one WebSocket per source and per
//! request, and never pings or times one out.
//!
//! Bounds: at most `max_connections` instances held at once; a dead
//! connection is replaced by the next lease, never retried by the pool (the
//! caller's backoff is what spaces the attempts, and Home Assistant counts
//! wrong logins per address).
//!
//! The ban-safe policy lives here, at the one place every connection goes
//! through: a token Home Assistant refused [`Settings::auth_attempts`] (3) times is not
//! sent to it again until the token changes (a rotated `hass.token_file`, an
//! edited spec). Home Assistant bans the address after a few wrong logins when
//! `http: ip_ban_enabled` is set (`login_attempts_threshold`, the operator's own number),
//! and the ban also locks the operator's own browser out.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use oxrtc_net::Tls;

use crate::api::HassApi;
use crate::error::HassError;
use crate::settings::Settings;
use crate::token::{TokenSource, fingerprint};
use crate::ws::{self, Client};

/// Refused (instance, token) pairs remembered at most.
const MAX_REFUSED: usize = 256;

struct Slot {
    client: tokio::sync::Mutex<Option<Client>>,
    users: AtomicUsize,
}

/// The shared connections of one server.
pub struct Pool {
    settings: Settings,
    tls: Tls,
    /// WebRTC sessions running over them (`hass.max_sessions`).
    sessions: AtomicUsize,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    /// Refusals per (address, token fingerprint).
    refused: Mutex<HashMap<String, u32>>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").field("instances", &self.held()).finish_non_exhaustive()
    }
}

/// A source's hold on an instance's connection; dropping it releases it.
pub struct Lease {
    pool: Arc<Pool>,
    key: String,
    slot: Arc<Slot>,
    client: Client,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease").field("alive", &self.client.is_alive()).finish_non_exhaustive()
    }
}

impl Lease {
    /// The typed calls over the shared connection.
    pub fn api(&self) -> HassApi {
        HassApi::new(self.client.clone())
    }

    /// The shared connection.
    pub fn client(&self) -> &Client {
        &self.client
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.slot.users.fetch_sub(1, Ordering::SeqCst) != 1 {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let (pool, key, slot) = (self.pool.clone(), self.key.clone(), self.slot.clone());
        runtime.spawn(async move {
            tokio::time::sleep(pool.settings.idle_close).await;
            let mut client = slot.client.lock().await;
            // Checked under the slot's lock: a lease that arrived meanwhile has counted itself.
            if slot.users.load(Ordering::SeqCst) == 0 {
                if let Some(client) = client.take() {
                    client.close();
                }
                pool.forget(&key, &slot);
            }
        });
    }
}

/// A place among the WebRTC sessions, given back when it is dropped.
#[derive(Debug)]
pub struct SessionPermit {
    pool: Arc<Pool>,
}

impl Drop for SessionPermit {
    fn drop(&mut self) {
        self.pool.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Pool {
    /// A pool with `settings`' bounds and `settings.extra_roots` as extra trust.
    pub fn new(settings: Settings) -> Arc<Self> {
        let tls = Tls::new(settings.extra_roots.clone());
        Arc::new(Self {
            settings,
            tls,
            sessions: AtomicUsize::new(0),
            slots: Mutex::new(HashMap::new()),
            refused: Mutex::new(HashMap::new()),
        })
    }

    /// The settings it runs with.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// A place among the WebRTC sessions (`hass.max_sessions` together, whatever
    /// the instance): [`HassError::Limit`] when they are all taken. Dropping the
    /// permit gives the place back.
    pub fn session(self: &Arc<Self>) -> Result<SessionPermit, HassError> {
        let max = self.settings.max_sessions;
        self.sessions
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < max).then_some(n + 1))
            .map_err(|_| HassError::Limit(format!("{max} WebRTC sessions are already running (hass.max_sessions)")))?;
        Ok(SessionPermit { pool: self.clone() })
    }

    /// WebRTC sessions running now.
    pub fn sessions(&self) -> usize {
        self.sessions.load(Ordering::SeqCst)
    }

    /// Instances held right now.
    pub fn held(&self) -> usize {
        self.slots.lock().map_or(0, |s| s.len())
    }

    /// The connection to the instance whose WebSocket is `ws_url`, opened with
    /// the token `token` gives (a file is read now) unless one is already open
    /// for the same address, certificate check and token source.
    pub async fn lease(self: &Arc<Self>, ws_url: &str, token: &TokenSource, verify: bool) -> Result<Lease, HassError> {
        let key = format!("{ws_url}|{verify}|{}", token.id());
        let slot = self.slot(&key)?;
        let mut held = slot.client.lock().await;
        let client = match held.as_ref().filter(|c| c.is_alive()) {
            Some(client) => client.clone(),
            None => match self.open(ws_url, token, verify).await {
                Ok(client) => {
                    *held = Some(client.clone());
                    client
                }
                Err(error) => {
                    *held = None;
                    self.forget_if_unused(&key, &slot);
                    return Err(error);
                }
            },
        };
        slot.users.fetch_add(1, Ordering::SeqCst);
        drop(held);
        Ok(Lease { pool: self.clone(), key, slot, client })
    }

    /// A fresh connection: the token read, the refusals counted, the login.
    async fn open(&self, ws_url: &str, token: &TokenSource, verify: bool) -> Result<Client, HassError> {
        let secret = token.read()?;
        let memo = format!("{ws_url}|{:016x}", fingerprint(&secret));
        if self.refusals(&memo) >= self.settings.auth_attempts {
            return Err(HassError::AuthInvalid);
        }
        let check = verify && self.settings.verify;
        if ws_url.starts_with("wss://") && !check {
            // Every connection, not once: an unchecked certificate is a standing choice to remember.
            tracing::warn!("hass: the certificate of {} is not checked", host_of(ws_url));
        }
        match ws::connect(ws_url, &secret, check, &self.settings, &self.tls).await {
            Ok(client) => {
                self.clear_refusals(&memo);
                Ok(client)
            }
            Err(HassError::AuthInvalid) => {
                if self.refuse(&memo) >= self.settings.auth_attempts {
                    tracing::warn!(
                        "hass: {} refused the token {} times; it is not tried again until the token changes (Home Assistant bans an address after repeated wrong logins)",
                        host_of(ws_url),
                        self.settings.auth_attempts
                    );
                }
                Err(HassError::AuthInvalid)
            }
            Err(other) => Err(other),
        }
    }

    fn refusals(&self, memo: &str) -> u32 {
        self.refused.lock().map_or(0, |r| r.get(memo).copied().unwrap_or(0))
    }

    fn refuse(&self, memo: &str) -> u32 {
        let Ok(mut refused) = self.refused.lock() else { return u32::MAX };
        if refused.len() >= MAX_REFUSED && !refused.contains_key(memo) {
            refused.clear();
        }
        let count = refused.entry(memo.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    fn clear_refusals(&self, memo: &str) {
        if let Ok(mut refused) = self.refused.lock() {
            refused.remove(memo);
        }
    }

    fn slot(&self, key: &str) -> Result<Arc<Slot>, HassError> {
        let mut slots = self.slots.lock().map_err(|_| HassError::Closed("the pool is poisoned".to_owned()))?;
        if let Some(slot) = slots.get(key) {
            return Ok(slot.clone());
        }
        if slots.len() >= self.settings.max_connections {
            // A slot nobody holds and that has no live connection is room.
            slots.retain(|_, s| {
                s.users.load(Ordering::SeqCst) > 0
                    || s.client.try_lock().is_ok_and(|c| c.as_ref().is_some_and(Client::is_alive))
            });
        }
        if slots.len() >= self.settings.max_connections {
            return Err(HassError::Limit(format!(
                "{} Home Assistant instances are already connected (hass.max_connections)",
                self.settings.max_connections
            )));
        }
        let slot = Arc::new(Slot { client: tokio::sync::Mutex::new(None), users: AtomicUsize::new(0) });
        slots.insert(key.to_owned(), slot.clone());
        Ok(slot)
    }

    fn forget_if_unused(&self, key: &str, slot: &Arc<Slot>) {
        if slot.users.load(Ordering::SeqCst) == 0 {
            self.forget(key, slot);
        }
    }

    /// Takes `slot` out of the table, if it is still the one under `key`.
    fn forget(&self, key: &str, slot: &Arc<Slot>) {
        let Ok(mut slots) = self.slots.lock() else { return };
        if slots.get(key).is_some_and(|s| Arc::ptr_eq(s, slot)) {
            slots.remove(key);
        }
    }
}

/// The host part of a `ws://`/`wss://` address, for a log line (no path, no query).
fn host_of(ws_url: &str) -> &str {
    let rest = ws_url.split_once("://").map_or(ws_url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
