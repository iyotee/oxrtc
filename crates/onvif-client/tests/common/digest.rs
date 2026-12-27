//! The camera side of an HTTP Digest (RFC 7616, `qop=auth`) and Basic
//! exchange, for the ladder tests: written from the RFC with nothing shared
//! with `http-auth`, so that the two cannot agree on a mistake.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use base64::Engine as _;
use md5::{Digest as _, Md5};
use sha2::Sha256;

pub const REALM: &str = "IP Camera";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Md5,
    Sha256,
}

impl Algorithm {
    fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha256 => "SHA-256",
        }
    }

    pub fn hex(self, text: &str) -> String {
        let bytes: Vec<u8> = match self {
            Self::Md5 => Md5::digest(text.as_bytes()).to_vec(),
            Self::Sha256 => Sha256::digest(text.as_bytes()).to_vec(),
        };
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// The `WWW-Authenticate` value of a Digest challenge.
pub fn challenge(algorithm: Algorithm, nonce: &str) -> String {
    format!("Digest realm=\"{REALM}\", qop=\"auth\", nonce=\"{nonce}\", opaque=\"op\", algorithm={}", algorithm.name())
}

/// The `key=value` pairs of a `Digest ...` header value.
fn params(header: &str) -> Vec<(String, String)> {
    let rest = header.trim().strip_prefix("Digest").unwrap_or("").trim();
    rest.split(',')
        .filter_map(|pair| pair.trim().split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().trim_matches('"').to_owned()))
        .collect()
}

pub fn param(header: &str, name: &str) -> Option<String> {
    params(header).into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// Whether `authorization` answers a challenge of `nonce` for `POST target`.
pub fn verify(
    authorization: &str,
    algorithm: Algorithm,
    nonce: &str,
    target: &str,
    user: &str,
    password: &str,
) -> bool {
    let get = |name: &str| param(authorization, name).unwrap_or_default();
    if get("nonce") != nonce || get("username") != user || get("uri") != target || get("qop") != "auth" {
        return false;
    }
    let ha1 = algorithm.hex(&format!("{user}:{REALM}:{password}"));
    let ha2 = algorithm.hex(&format!("POST:{target}"));
    let expected = algorithm.hex(&format!("{ha1}:{nonce}:{}:{}:auth:{ha2}", get("nc"), get("cnonce")));
    expected == get("response")
}

/// Whether `authorization` is the Basic answer for `user`/`password`.
pub fn verify_basic(authorization: &str, user: &str, password: &str) -> bool {
    let want = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    authorization.trim() == format!("Basic {want}")
}
