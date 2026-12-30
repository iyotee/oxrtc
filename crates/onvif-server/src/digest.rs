//! HTTP Digest authentication of the device (RFC 7616; F18 OVC3): MD5 and
//! SHA-256, `qop=auth`, server nonces bound to the peer and aged, no `nc`
//! taken twice, a bounded nonce table.
//!
//! A device offers both algorithms in one `401` (two `WWW-Authenticate`
//! headers, the stronger first, as RFC 7616 section 3.7 lets a server do);
//! the client answers with the one it supports. A request is checked in an
//! order that learns nothing without the password: the response is computed
//! first, and only a response that is right is then looked at for its nonce
//! (a right response on an unknown or old nonce is `stale`, not a failure).

use std::collections::HashMap;
use std::fmt::Write;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use md5::Md5;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::limits::Limits;
use crate::nc::Taken;

/// The longest `Authorization` header read; anything longer is refused.
pub const MAX_AUTHORIZATION: usize = 1024;
/// The most parameters of one header.
const MAX_PARAMS: usize = 16;
/// The longest value of one parameter.
const MAX_VALUE: usize = 256;

/// The hash a Digest exchange uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    /// `MD5`, the RFC 2617 hash.
    Md5,
    /// `SHA-256`, RFC 7616's.
    Sha256,
}

impl Algorithm {
    fn name(self) -> &'static str {
        match self {
            Algorithm::Md5 => "MD5",
            Algorithm::Sha256 => "SHA-256",
        }
    }

    fn parse(text: &str) -> Option<Algorithm> {
        if text.eq_ignore_ascii_case("MD5") {
            Some(Algorithm::Md5)
        } else if text.eq_ignore_ascii_case("SHA-256") {
            Some(Algorithm::Sha256)
        } else {
            None
        }
    }

    fn hex(self, text: &str) -> String {
        match self {
            Algorithm::Md5 => to_hex(&Md5::digest(text.as_bytes())),
            Algorithm::Sha256 => to_hex(&Sha256::digest(text.as_bytes())),
        }
    }
}

/// Lower-case hexadecimal.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// What checking one `Authorization: Digest` header found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The credential and the nonce are right.
    Granted,
    /// The credential is right but its nonce is unknown or old: ask again
    /// with `stale=true`, which is no failure.
    Stale,
    /// Wrong user, password, realm, algorithm, address or a replayed `nc`:
    /// a guess.
    Rejected,
}

#[derive(Debug, Clone, Copy)]
struct Issued {
    at: i64,
    /// The order the nonces were made in: what "the oldest" means within one
    /// second.
    seq: u64,
    group: IpAddr,
    /// The `nc`s taken.
    taken: Taken,
}

/// The request a Digest header is checked for.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The `Authorization` header's value (`Digest ...`).
    pub header: &'a str,
    /// The HTTP method.
    pub method: &'a str,
    /// The request target (path and query) as the request line wrote it.
    pub target: &'a str,
    /// The peer's address.
    pub peer: Option<IpAddr>,
    /// Now, in Unix seconds.
    pub now: i64,
}

/// The server nonces handed out and the Digest exchange over them.
#[derive(Debug)]
pub struct DigestTable {
    realm: String,
    ttl: i64,
    max: usize,
    per_address: usize,
    nonces: Mutex<HashMap<String, Issued>>,
    made: AtomicU64,
}

fn group(peer: Option<IpAddr>) -> IpAddr {
    peer.map_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), oxrtc_core::per_ip::group)
}

fn new_nonce() -> String {
    let mut raw = [0u8; 16];
    if getrandom::fill(&mut raw).is_err() {
        // The operating system's source failed: a nonce no one can guess is
        // impossible, so none is made (a request then gets no challenge it
        // could answer, never a predictable one).
        return String::new();
    }
    to_hex(&raw)
}

impl DigestTable {
    /// A table for `realm` with the bounds of `limits`.
    pub fn new(realm: &str, limits: &Limits) -> Self {
        Self {
            realm: realm.chars().filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\').collect(),
            ttl: limits.digest_nonce_secs.max(1),
            max: limits.max_digest_nonces.max(1),
            per_address: limits.max_digest_nonces_per_address.max(1),
            nonces: Mutex::new(HashMap::new()),
            made: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Issued>> {
        self.nonces.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nonces held now.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no nonce is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `WWW-Authenticate` values of a `401` to `peer`: MD5 first, SHA-256
    /// second, one nonce shared by both. A client signs with the first it
    /// reads, and the Windows build of curl (SSPI) answers a SHA-256 first
    /// with "an authentication function returned an error" and never signs,
    /// measured; one that scans for the strongest still finds it. Empty when
    /// no nonce could be made.
    pub fn challenge(&self, peer: Option<IpAddr>, now: i64, stale: bool) -> Vec<String> {
        let nonce = new_nonce();
        if nonce.is_empty() {
            return Vec::new();
        }
        let g = group(peer);
        {
            let mut table = self.lock();
            let ttl = self.ttl;
            table.retain(|_, n| now - n.at < ttl);
            // One address holds its share: of its own the unanswered ones go
            // first and the oldest of those, so a flood of challenges from one
            // place never evicts anyone else's, nor (behind a NAT or a proxy,
            // where many clients are one address) a session in use.
            let mut mine: Vec<(bool, u64, String)> = table
                .iter()
                .filter(|(_, n)| n.group == g)
                .map(|(k, n)| (!n.taken.unused(), n.seq, k.clone()))
                .collect();
            if mine.len() >= self.per_address {
                mine.sort();
                for (_, _, k) in mine.iter().take(mine.len() + 1 - self.per_address) {
                    table.remove(k);
                }
            }
            if table.len() >= self.max {
                let oldest = table.iter().min_by_key(|(_, n)| n.seq).map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    table.remove(&k);
                }
            }
            let seq = self.made.fetch_add(1, Ordering::Relaxed);
            table.insert(nonce.clone(), Issued { at: now, seq, group: g, taken: Taken::default() });
        }
        let stale = if stale { ", stale=true" } else { "" };
        [Algorithm::Md5, Algorithm::Sha256]
            .into_iter()
            .map(|a| {
                format!(
                    "Digest realm=\"{}\", qop=\"auth\", algorithm={}, nonce=\"{nonce}\"{stale}",
                    self.realm,
                    a.name()
                )
            })
            .collect()
    }

    /// Checks one `Authorization` header value (`Digest ...`) for a request
    /// of `method` to `target` from `peer`.
    pub fn verify(&self, request: &Request<'_>, user: &str, password: &str) -> Outcome {
        let Request { header, method, target, peer, now } = *request;
        let Some(params) = parse_params(header) else { return Outcome::Rejected };
        let get = |name: &str| params.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
        let (Some(username), Some(realm), Some(nonce), Some(uri), Some(response)) =
            (get("username"), get("realm"), get("nonce"), get("uri"), get("response"))
        else {
            return Outcome::Rejected;
        };
        let algorithm = match get("algorithm") {
            None => Algorithm::Md5,
            Some(a) => match Algorithm::parse(a) {
                Some(a) => a,
                None => return Outcome::Rejected,
            },
        };
        if get("userhash").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
            return Outcome::Rejected;
        }
        let qop = get("qop");
        let (nc_text, cnonce) = (get("nc"), get("cnonce"));
        let nc = match (qop, nc_text, cnonce) {
            (Some(q), Some(nc), Some(_)) if q.eq_ignore_ascii_case("auth") => match parse_nc(nc) {
                Some(n) => Some(n),
                None => return Outcome::Rejected,
            },
            (None, _, _) => None,
            _ => return Outcome::Rejected,
        };
        let ha1 = algorithm.hex(&format!("{username}:{realm}:{password}"));
        let ha2 = algorithm.hex(&format!("{method}:{uri}"));
        let expected = match (nc_text, cnonce) {
            (Some(nc), Some(cn)) if qop.is_some() => algorithm.hex(&format!("{ha1}:{nonce}:{nc}:{cn}:auth:{ha2}")),
            _ => algorithm.hex(&format!("{ha1}:{nonce}:{ha2}")),
        };
        let right = bool::from(expected.as_bytes().ct_eq(response.to_ascii_lowercase().as_bytes()))
            & bool::from(username.as_bytes().ct_eq(user.as_bytes()))
            & (realm == self.realm);
        if !right {
            return Outcome::Rejected;
        }
        if !uri_names(uri, target) {
            return Outcome::Rejected;
        }
        let g = group(peer);
        let mut table = self.lock();
        let Some(issued) = table.get_mut(nonce) else { return Outcome::Stale };
        if now - issued.at >= self.ttl {
            table.remove(nonce);
            return Outcome::Stale;
        }
        if issued.group != g {
            // A nonce issued to another address: a copied header.
            return Outcome::Rejected;
        }
        match nc {
            Some(n) if issued.taken.take(n) => Outcome::Granted,
            None if issued.taken.unused() => {
                issued.taken.spend();
                Outcome::Granted
            }
            _ => Outcome::Rejected,
        }
    }
}

/// `nc` is eight hexadecimal digits.
fn parse_nc(text: &str) -> Option<u32> {
    if text.len() != 8 {
        return None;
    }
    u32::from_str_radix(text, 16).ok().filter(|n| *n > 0)
}

/// Whether `uri` (as the client signed it) is the request's target: equal to
/// it, or its path and query when the client wrote an absolute URI.
fn uri_names(uri: &str, target: &str) -> bool {
    if uri == target {
        return true;
    }
    let rest = uri.strip_prefix("http://").or_else(|| uri.strip_prefix("https://"));
    match rest.and_then(|r| r.find('/').map(|i| r.split_at(i).1)) {
        Some(path) => path == target,
        None => false,
    }
}

/// The parameters of `Digest a=b, c="d"`: at most [`MAX_PARAMS`] of at most
/// [`MAX_VALUE`] bytes, in a header of at most [`MAX_AUTHORIZATION`].
pub fn parse_params(header: &str) -> Option<Vec<(String, String)>> {
    if header.len() > MAX_AUTHORIZATION {
        return None;
    }
    let (scheme, rest) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("digest") {
        return None;
    }
    let mut out = Vec::new();
    let mut chars = rest.trim().chars().peekable();
    loop {
        while chars.next_if(|c| *c == ',' || c.is_ascii_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return Some(out);
        }
        let mut name = String::new();
        while let Some(c) = chars.next_if(|c| *c != '=' && *c != ',') {
            name.push(c);
        }
        let name = name.trim().to_string();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return None;
        }
        let mut value = String::new();
        if chars.next_if_eq(&'=').is_some() {
            while chars.next_if(|c| c.is_ascii_whitespace()).is_some() {}
            if chars.next_if_eq(&'"').is_some() {
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => value.push(chars.next()?),
                        c => value.push(c),
                    }
                    if value.len() > MAX_VALUE {
                        return None;
                    }
                }
            } else {
                while let Some(c) = chars.next_if(|c| *c != ',' && !c.is_ascii_whitespace()) {
                    value.push(c);
                    if value.len() > MAX_VALUE {
                        return None;
                    }
                }
            }
        }
        if out.len() >= MAX_PARAMS {
            return None;
        }
        out.push((name, value));
    }
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
