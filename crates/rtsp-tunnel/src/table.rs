//! The halves of HTTP tunnels still waiting for their other half.
//!
//! A server holds a `GET` (or a `POST`) here under its cookie until the other
//! one comes, from the same address, within [`TableLimits::expiry`]. The table
//! is bounded in all and per address, so that half-open tunnels cost a known
//! amount and one host cannot take every place.
//!
//! MediaMTX 1.21.3, measured: it joins a `POST` only to a `GET` from the same
//! IP address and gives a lone `GET` up after about 5 seconds; it does not join
//! a `GET` that arrives after its `POST`. Here either may come first (two
//! connections opened at once can be accepted in either order).
//!
//! The value held for a half is the caller's (a connection): dropping it, on
//! expiry, closes it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use crate::quicktime::Half;

/// The table's bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLimits {
    /// The most halves waiting.
    pub pending: usize,
    /// The most halves waiting from one address.
    pub per_address: usize,
    /// How long a half waits for the other.
    pub expiry: Duration,
}

impl Default for TableLimits {
    fn default() -> Self {
        Self { pending: 256, per_address: 8, expiry: Duration::from_secs(10) }
    }
}

/// Why a half is refused. Its connection is to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TableError {
    /// [`TableLimits::pending`] halves are already waiting.
    #[error("too many half-open HTTP tunnels")]
    Full,
    /// [`TableLimits::per_address`] halves from this address are waiting.
    #[error("too many half-open HTTP tunnels from this address")]
    AddressFull,
    /// The same half of this cookie is already waiting: the first keeps its
    /// place.
    #[error("this half of the HTTP tunnel is already waiting")]
    Duplicate,
    /// The other half of this cookie waits for another address.
    #[error("the two halves of an HTTP tunnel come from different addresses")]
    OtherAddress,
}

/// What offering a half gave.
#[derive(Debug)]
pub enum Offer<T> {
    /// It waits for the other half.
    Waiting,
    /// Both halves are here.
    Joined {
        /// The `GET`'s value.
        get: T,
        /// The `POST`'s value.
        post: T,
    },
}

#[derive(Debug)]
struct Pending<T> {
    half: Half,
    address: IpAddr,
    since: Instant,
    value: T,
}

/// The waiting halves.
#[derive(Debug)]
pub struct TunnelTable<T> {
    limits: TableLimits,
    waiting: HashMap<String, Pending<T>>,
}

impl<T> TunnelTable<T> {
    /// An empty table.
    pub fn new(limits: TableLimits) -> Self {
        Self { limits, waiting: HashMap::new() }
    }

    /// How many halves wait.
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// Whether none waits.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Takes a half that has just sent its head: joins it with its other half,
    /// or keeps it waiting. Expired halves are dropped first.
    ///
    /// # Errors
    ///
    /// [`TableError`], with the value handed back so that its connection can be
    /// answered before it is dropped.
    pub fn offer(
        &mut self,
        cookie: &str,
        half: Half,
        address: IpAddr,
        value: T,
        now: Instant,
    ) -> Result<Offer<T>, (TableError, T)> {
        self.expire(now);
        let address = address.to_canonical();
        if let Some(other) = self.waiting.get(cookie) {
            if other.half == half {
                return Err((TableError::Duplicate, value));
            }
            if other.address != address {
                return Err((TableError::OtherAddress, value));
            }
            if let Some(other) = self.waiting.remove(cookie) {
                let (get, post) = match half {
                    Half::Get => (value, other.value),
                    Half::Post => (other.value, value),
                };
                return Ok(Offer::Joined { get, post });
            }
            return Err((TableError::Duplicate, value));
        }
        if self.waiting.len() >= self.limits.pending {
            return Err((TableError::Full, value));
        }
        if self.waiting.values().filter(|p| p.address == address).count() >= self.limits.per_address {
            return Err((TableError::AddressFull, value));
        }
        self.waiting.insert(cookie.to_owned(), Pending { half, address, since: now, value });
        Ok(Offer::Waiting)
    }

    /// Drops the halves that have waited [`TableLimits::expiry`]; how many.
    pub fn expire(&mut self, now: Instant) -> usize {
        let before = self.waiting.len();
        let expiry = self.limits.expiry;
        self.waiting.retain(|_, p| now.saturating_duration_since(p.since) < expiry);
        before - self.waiting.len()
    }

    /// When the oldest half expires: when to call [`TunnelTable::expire`].
    pub fn next_expiry(&self) -> Option<Instant> {
        self.waiting.values().map(|p| p.since).min().and_then(|since| since.checked_add(self.limits.expiry))
    }

    /// Removes a half whose connection ended while it waited.
    pub fn remove(&mut self, cookie: &str, half: Half) -> Option<T> {
        if self.waiting.get(cookie).is_some_and(|p| p.half == half) {
            return self.waiting.remove(cookie).map(|p| p.value);
        }
        None
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
