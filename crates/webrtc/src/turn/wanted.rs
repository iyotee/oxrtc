//! The usable servers of a configuration, and the pairs `AUTH_SECRET` makes
//! for them (D162).

use tracing::{info, warn};

use super::Credentials;
use super::servers::{IceServer, MAX_PROBES, MAX_RELAYS};
use super::url::{Kind, ServerUrl, UrlError, parse};
use crate::turn_rest;

/// The usable servers of a configuration.
pub(super) struct Wanted {
    pub(super) relays: Vec<(ServerUrl, Credentials)>,
    pub(super) probes: Vec<ServerUrl>,
    /// `now`, and the pairs of the allocations alive now: an `AUTH_SECRET`
    /// entry keeps the pair its allocation has until it is half spent.
    now: u64,
    alive: Vec<(ServerUrl, Credentials)>,
    /// When the first generated pair is due to be replaced (Unix seconds).
    pub(super) renew_at: Option<u64>,
}

impl Wanted {
    /// A URL that cannot be used is warned about by its position: a
    /// malformed one may hold anything, a credential included.
    pub(super) fn of(config: &[IceServer], alive: Vec<(ServerUrl, Credentials)>, now: u64) -> Self {
        let mut wanted = Self { relays: Vec::new(), probes: Vec::new(), now, alive, renew_at: None };
        for (entry, server) in config.iter().enumerate() {
            for (index, raw) in server.urls.iter().enumerate() {
                let url = match parse(raw) {
                    Ok(url) => url,
                    // A valid URL of a transport not supported (`stuns:`, TLS
                    // to a STUN server): said, not warned.
                    Err(reason @ UrlError::Secure(_)) => {
                        info!(entry, url = index, %reason, "webrtc.ice_servers: URL not used");
                        continue;
                    }
                    Err(reason) => {
                        warn!(entry, url = index, %reason, "webrtc.ice_servers: URL not used");
                        continue;
                    }
                };
                wanted.add(url, server, entry);
            }
        }
        wanted
    }

    fn add(&mut self, url: ServerUrl, server: &IceServer, entry: usize) {
        match url.kind {
            Kind::Stun if self.probes.len() < MAX_PROBES => {
                if !self.probes.contains(&url) {
                    self.probes.push(url);
                }
            }
            Kind::Turn if self.relays.len() < MAX_RELAYS => {
                let (Some(username), Some(password)) = (&server.username, &server.credential) else {
                    warn!(entry, server = %url, "webrtc.ice_servers: a TURN server needs a username and a credential");
                    return;
                };
                let credentials = if username == turn_rest::AUTH_SECRET {
                    match self.generated(&url, password) {
                        Some(credentials) => credentials,
                        None => {
                            warn!(entry, server = %url, "webrtc.ice_servers: AUTH_SECRET needs a non-empty credential (the shared secret) and a random source");
                            return;
                        }
                    }
                } else {
                    Credentials { username: username.clone(), password: password.clone() }
                };
                if !self.relays.iter().any(|(u, c)| *u == url && *c == credentials) {
                    self.relays.push((url, credentials));
                }
            }
            _ => warn!(entry, server = %url, "webrtc.ice_servers: too many servers of this kind; not used"),
        }
    }
}

impl Wanted {
    /// The pair for an `AUTH_SECRET` entry at `url`: the one its allocation
    /// has while more than [`turn_rest::RENEW_WITHIN`] is left (a replacement
    /// that changes nothing keeps its allocation), else a new one.
    fn generated(&mut self, url: &ServerUrl, secret: &str) -> Option<Credentials> {
        if secret.is_empty() {
            return None;
        }
        let kept = self.alive.iter().filter(|(u, _)| u == url).find_map(|(_, c)| {
            let expires = turn_rest::expiry_under(secret, c)?;
            (turn_rest::renew_at(expires) > self.now).then(|| (expires, c.clone()))
        });
        let (expires, credentials) = match kept {
            Some(found) => found,
            None => {
                let minted = turn_rest::mint_now(secret, self.now)?;
                (turn_rest::expiry_of(&minted.username)?, minted)
            }
        };
        let due = turn_rest::renew_at(expires);
        self.renew_at = Some(self.renew_at.map_or(due, |first| first.min(due)));
        Some(credentials)
    }
}
