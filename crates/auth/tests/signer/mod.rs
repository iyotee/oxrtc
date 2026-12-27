//! An Ed25519 identity for the socket tests: publishes its key as a JWK and
//! signs tokens under any `kid`. The key is generated in memory and dropped.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::string_slice)]

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const PAYLOAD: &str = r#"{"sub":"alice","exp":4102444800,"oxrtc_permissions":[{"action":"read","path":""}]}"#;

pub struct Signer {
    kid: String,
    pair: Ed25519KeyPair,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

impl Signer {
    pub fn new(kid: &str) -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("random source");
        Self { kid: kid.to_owned(), pair: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("generated key") }
    }

    /// The public key as a JWK of a JWKS.
    pub fn jwk(&self) -> String {
        format!(
            r#"{{"kty":"OKP","crv":"Ed25519","x":"{}","kid":"{}","use":"sig"}}"#,
            b64(self.pair.public_key().as_ref()),
            self.kid
        )
    }

    /// A token signed by this key that names `kid` in its header.
    pub fn token(&self, kid: &str) -> String {
        let input =
            format!("{}.{}", b64(format!(r#"{{"alg":"EdDSA","kid":"{kid}"}}"#).as_bytes()), b64(PAYLOAD.as_bytes()));
        format!("{input}.{}", b64(self.pair.sign(input.as_bytes()).as_ref()))
    }
}
