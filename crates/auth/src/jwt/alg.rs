//! The signature algorithms a token may name, and the family of key each one
//! needs.
//!
//! `none` is not here: a header that names it parses to nothing, so it can
//! never be allowed by any list.

use std::fmt;

/// The curve of an elliptic-curve key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Curve {
    /// NIST P-256 (`ES256`).
    P256,
    /// NIST P-384 (`ES384`).
    P384,
    /// NIST P-521 (`ES512`).
    P521,
}

impl Curve {
    /// The JWK name (`crv`).
    pub fn name(self) -> &'static str {
        match self {
            Self::P256 => "P-256",
            Self::P384 => "P-384",
            Self::P521 => "P-521",
        }
    }

    /// The curve a JWK `crv` names.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "P-256" => Some(Self::P256),
            "P-384" => Some(Self::P384),
            "P-521" => Some(Self::P521),
            _ => None,
        }
    }

    /// Bytes of one coordinate.
    pub fn coordinate_len(self) -> usize {
        match self {
            Self::P256 => 32,
            Self::P384 => 48,
            Self::P521 => 66,
        }
    }
}

/// Which kind of key an algorithm verifies with. A key fixes its family and
/// never leaves it: an RSA public key is not an HMAC secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    /// An RSA public key (PKCS#1 v1.5 and PSS).
    Rsa,
    /// An elliptic-curve public key on this curve.
    Ec(Curve),
    /// An Ed25519 public key.
    Ed25519,
    /// A shared secret.
    Hmac,
}

/// A JWS signature algorithm.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Algorithm {
    /// RSASSA-PKCS1-v1_5 with SHA-256.
    Rs256,
    /// RSASSA-PKCS1-v1_5 with SHA-384.
    Rs384,
    /// RSASSA-PKCS1-v1_5 with SHA-512.
    Rs512,
    /// RSASSA-PSS with SHA-256.
    Ps256,
    /// RSASSA-PSS with SHA-384.
    Ps384,
    /// RSASSA-PSS with SHA-512.
    Ps512,
    /// ECDSA P-256 with SHA-256, signature as raw `r || s`.
    Es256,
    /// ECDSA P-384 with SHA-384.
    Es384,
    /// ECDSA P-521 with SHA-512.
    Es512,
    /// Ed25519.
    EdDsa,
    /// HMAC with SHA-256.
    Hs256,
    /// HMAC with SHA-384.
    Hs384,
    /// HMAC with SHA-512.
    Hs512,
}

/// Every algorithm, in the order the documentation lists them.
pub const ALL: [Algorithm; 13] = [
    Algorithm::Rs256,
    Algorithm::Rs384,
    Algorithm::Rs512,
    Algorithm::Ps256,
    Algorithm::Ps384,
    Algorithm::Ps512,
    Algorithm::Es256,
    Algorithm::Es384,
    Algorithm::Es512,
    Algorithm::EdDsa,
    Algorithm::Hs256,
    Algorithm::Hs384,
    Algorithm::Hs512,
];

/// What a configuration allows when it names nothing: the asymmetric families
/// an identity server signs with, never a shared secret.
pub const DEFAULT_ALLOWED: [Algorithm; 4] = [Algorithm::Rs256, Algorithm::Ps256, Algorithm::Es256, Algorithm::EdDsa];

impl Algorithm {
    /// The name in a header (`alg`) and in the configuration. Case matters, as
    /// in RFC 7518: `rs256` is not an algorithm.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rs256 => "RS256",
            Self::Rs384 => "RS384",
            Self::Rs512 => "RS512",
            Self::Ps256 => "PS256",
            Self::Ps384 => "PS384",
            Self::Ps512 => "PS512",
            Self::Es256 => "ES256",
            Self::Es384 => "ES384",
            Self::Es512 => "ES512",
            Self::EdDsa => "EdDSA",
            Self::Hs256 => "HS256",
            Self::Hs384 => "HS384",
            Self::Hs512 => "HS512",
        }
    }

    /// The algorithm a header or a configuration names, `None` for anything
    /// else, `none` included.
    pub fn parse(name: &str) -> Option<Self> {
        ALL.iter().copied().find(|algorithm| algorithm.name() == name)
    }

    /// The family of key this algorithm verifies with.
    pub fn family(self) -> Family {
        match self {
            Self::Rs256 | Self::Rs384 | Self::Rs512 | Self::Ps256 | Self::Ps384 | Self::Ps512 => Family::Rsa,
            Self::Es256 => Family::Ec(Curve::P256),
            Self::Es384 => Family::Ec(Curve::P384),
            Self::Es512 => Family::Ec(Curve::P521),
            Self::EdDsa => Family::Ed25519,
            Self::Hs256 | Self::Hs384 | Self::Hs512 => Family::Hmac,
        }
    }

    /// Bytes of the signature for the algorithms where it has one length
    /// (ECDSA's `r || s`, Ed25519, HMAC); `None` for RSA, whose length is the
    /// key's.
    pub fn signature_len(self) -> Option<usize> {
        match self {
            Self::Es256 => Some(64),
            Self::Es384 => Some(96),
            Self::Es512 => Some(132),
            Self::EdDsa => Some(64),
            Self::Hs256 => Some(32),
            Self::Hs384 => Some(48),
            Self::Hs512 => Some(64),
            _ => None,
        }
    }
}

impl fmt::Display for Algorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_round_trips_and_none_is_nothing() {
        for algorithm in ALL {
            assert_eq!(Algorithm::parse(algorithm.name()), Some(algorithm));
        }
        for refused in ["none", "None", "NONE", "", "rs256", "HS257", "ES256K", "RS256 ", "Ed25519", "eddsa"] {
            assert_eq!(Algorithm::parse(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_family_is_never_shared_between_a_public_key_and_a_secret() {
        assert_eq!(Algorithm::Rs256.family(), Family::Rsa);
        assert_eq!(Algorithm::Ps512.family(), Family::Rsa);
        assert_eq!(Algorithm::Es384.family(), Family::Ec(Curve::P384));
        assert_ne!(Algorithm::Hs256.family(), Algorithm::Rs256.family());
        assert!(!DEFAULT_ALLOWED.iter().any(|a| a.family() == Family::Hmac));
    }

    #[test]
    fn the_curves_name_themselves_as_a_jwk_does() {
        for curve in [Curve::P256, Curve::P384, Curve::P521] {
            assert_eq!(Curve::parse(curve.name()), Some(curve));
        }
        assert_eq!(Curve::parse("secp256k1"), None);
        assert_eq!(Curve::P521.coordinate_len(), 66);
    }
}
