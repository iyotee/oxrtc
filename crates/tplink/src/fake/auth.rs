//! The camera side of an RFC 2617/7616 Digest exchange, as much of it as a
//! Tapo or Vigi `/stream` endpoint speaks: `qop=auth`, MD5 (the SHA-256 of
//! `encrypt_type="3"` is the *password's* hash, not the Digest's own), the
//! challenge it issues and the check of the `Authorization` answer. Written
//! from the RFC, with nothing shared with the client in `session.rs` that
//! could make the two agree on a mistake.

use md5::{Digest as _, Md5};
use sha2::Sha256;

/// The realm the fake announces.
pub(super) const REALM: &str = "TP-LINK IP-Camera";

/// Lowercase hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `MD5` of `text`, lowercase hex.
pub(super) fn md5_hex(text: &str) -> String {
    hex(Md5::digest(text.as_bytes()).as_ref())
}

/// `SHA-256` of `text`, lowercase hex.
fn sha256_hex(text: &str) -> String {
    hex(Sha256::digest(text.as_bytes()).as_ref())
}

/// The `WWW-Authenticate` value of a challenge: `encrypt_type="3"` tells a
/// client the camera's password is the SHA-256 of the cloud password, as the
/// firmware that has it does.
pub(super) fn challenge(nonce: &str, opaque: &str, sha256_password: bool) -> String {
    let mut value = format!("Digest realm=\"{REALM}\", qop=\"auth\", nonce=\"{nonce}\", opaque=\"{opaque}\"");
    if sha256_password {
        value.push_str(", encrypt_type=\"3\"");
    }
    value
}

/// The `key=value` pairs of a `Digest ...` header value, names lowercased,
/// quotes removed. A value with a comma in it is not supported (none of the
/// fields a client sends here carries one).
pub(super) fn params(header: &str) -> Vec<(String, String)> {
    let body = header.trim().strip_prefix("Digest").unwrap_or(header).trim();
    body.split(',')
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_owned()))
        })
        .collect()
}

fn param<'p>(list: &'p [(String, String)], name: &str) -> Option<&'p str> {
    list.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

/// Whether `authorization` answers a challenge carrying `nonce`, for
/// `POST <target>`, as `user` with `password`.
pub(super) fn verify(authorization: &str, nonce: &str, target: &str, user: &str, password: &str) -> bool {
    let list = params(authorization);
    let get = |name: &str| param(&list, name).unwrap_or_default();
    if get("username") != user || get("realm") != REALM || get("nonce") != nonce || get("uri") != target {
        return false;
    }
    let hash =
        |text: &str| if get("algorithm").eq_ignore_ascii_case("sha-256") { sha256_hex(text) } else { md5_hex(text) };
    let ha1 = hash(&format!("{user}:{REALM}:{password}"));
    let ha2 = hash(&format!("POST:{target}"));
    let expected = if get("qop").is_empty() {
        hash(&format!("{ha1}:{nonce}:{ha2}"))
    } else {
        hash(&format!("{ha1}:{nonce}:{}:{}:{}:{ha2}", get("nc"), get("cnonce"), get("qop")))
    };
    get("response").eq_ignore_ascii_case(&expected)
}
