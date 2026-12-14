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

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use oxrtc_core::Secret;
use oxrtc_net::Tls;

use crate::api::HassApi;
use crate::error::HassError;
use crate::settings::Settings;
use crate::ws::{self, Client};

struct Slot {
    client: tokio::sync::Mutex<Option<Client>>,
    users: AtomicUsize,
}

/// The shared connections of one server.
pub struct Pool {
    settings: Settings,
    tls: Tls,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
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
                if let Ok(mut slots) = pool.slots.lock() {
                    if slots.get(&key).is_some_and(|s| Arc::ptr_eq(s, &slot)) {
                        slots.remove(&key);
                    }
                }
            }
        });
    }
}

fn fingerprint(token: &Secret) -> u64 {
    let mut hasher = DefaultHasher::new();
    token.expose().hash(&mut hasher);
    hasher.finish()
}

impl Pool {
    /// A pool with `settings`' bounds and `settings.extra_roots` as extra trust.
    pub fn new(settings: Settings) -> Arc<Self> {
        let tls = Tls::new(settings.extra_roots.clone());
        Arc::new(Self { settings, tls, slots: Mutex::new(HashMap::new()) })
    }

    /// The settings it runs with.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Instances held right now.
    pub fn held(&self) -> usize {
        self.slots.lock().map_or(0, |s| s.len())
    }

    /// The connection to the instance whose WebSocket is `ws_url`, opened with
    /// `token` unless one is already open for the same address, certificate
    /// check and token.
    pub async fn lease(self: &Arc<Self>, ws_url: &str, token: &Secret, verify: bool) -> Result<Lease, HassError> {
        let key = format!("{ws_url}|{verify}|{:016x}", fingerprint(token));
        let slot = self.slot(&key)?;
        let mut held = slot.client.lock().await;
        let client = match held.as_ref().filter(|c| c.is_alive()) {
            Some(client) => client.clone(),
            None => {
                let fresh = ws::connect(ws_url, token, verify && self.settings.verify, &self.settings, &self.tls).await;
                match fresh {
                    Ok(client) => {
                        *held = Some(client.clone());
                        client
                    }
                    Err(error) => {
                        *held = None;
                        self.forget_if_unused(&key, &slot);
                        return Err(error);
                    }
                }
            }
        };
        slot.users.fetch_add(1, Ordering::SeqCst);
        drop(held);
        Ok(Lease { pool: self.clone(), key, slot, client })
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
            if let Ok(mut slots) = self.slots.lock() {
                if slots.get(key).is_some_and(|s| Arc::ptr_eq(s, slot)) {
                    slots.remove(key);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
