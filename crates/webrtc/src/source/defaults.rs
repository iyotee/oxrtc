//! The defaults every pulled session starts from, shared by the factory and
//! each driver it builds so that a change made while the server runs reaches
//! the next session without a restart (D22 for a viewer's side; here for the
//! client's).

use std::sync::{Arc, PoisonError, RwLock};

use oxrtc_core::{IceServer, PeerConfig};

/// A [`PeerConfig`] behind a handle that can be cloned and changed.
///
/// A session already running keeps the servers it was opened with: ICE
/// servers are read when a session starts, and a source that is reconnecting
/// reads them again.
#[derive(Clone, Default)]
pub struct PullDefaults(Arc<RwLock<PeerConfig>>);

impl PullDefaults {
    /// A handle holding `config`.
    pub fn new(config: PeerConfig) -> Self {
        Self(Arc::new(RwLock::new(config)))
    }

    /// The configuration the next session starts from.
    pub fn get(&self) -> PeerConfig {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Replaces the ICE servers the next session starts from (what
    /// `PUT /api/webrtc/ice` sets for viewers).
    pub fn set_ice_servers(&self, servers: Vec<IceServer>) {
        self.0.write().unwrap_or_else(PoisonError::into_inner).ice_servers = servers;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_seen_by_every_clone() {
        let defaults = PullDefaults::new(PeerConfig::default());
        let other = defaults.clone();
        assert!(other.get().ice_servers.is_empty());
        defaults.set_ice_servers(vec![IceServer::new(vec!["stun:stun.example.net:3478".into()])]);
        assert_eq!(other.get().ice_servers.len(), 1);
        defaults.set_ice_servers(Vec::new());
        assert!(other.get().ice_servers.is_empty());
    }

    #[test]
    fn the_servers_change_and_the_rest_stays() {
        let mut config = PeerConfig::default();
        config.timeouts.handshake = std::time::Duration::from_secs(42);
        let defaults = PullDefaults::new(config);
        defaults.set_ice_servers(vec![IceServer::new(vec!["stun:a.example.net".into()])]);
        assert_eq!(defaults.get().timeouts.handshake, std::time::Duration::from_secs(42));
    }
}
