//! Verification keys: public keys read from PEM, built from a JWK's numbers,
//! or a shared secret. A key fixes its family when it is made and never leaves
//! it, which is what stops an RSA public key from being used as an HMAC secret
//! (algorithm confusion): there is no code path that turns one into the other.

use std::fmt;

use super::alg::{Curve, Family};
use super::der::{self, Reader};
use super::pem;

/// The smallest RSA modulus accepted, in bits.
pub const MIN_RSA_BITS: usize = 2048;
/// The largest RSA modulus the verifier supports, in bits.
pub const MAX_RSA_BITS: usize = 8192;
/// The shortest shared secret accepted, in bytes (RFC 7518 5.2.3 asks for the
/// hash's length; 32 is SHA-256's).
pub const MIN_SECRET_BYTES: usize = 32;
/// The longest shared secret accepted, in bytes.
pub const MAX_SECRET_BYTES: usize = 1024;

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_P521: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x23];
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];

/// Why a key was refused. Never quotes key material.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The PEM text is not PEM.
    #[error("the key file is not valid PEM: {0}")]
    Pem(String),
    /// The block is a private key: a verifier is given the public half only.
    #[error("a private key was given where a public key is wanted")]
    PrivateKey,
    /// A PEM label or DER structure this reader does not take.
    #[error("not a supported public key: {0}")]
    Unsupported(&'static str),
    /// The DER is cut, nested wrongly or has trailing bytes.
    #[error("the public key's DER is malformed")]
    Malformed,
    /// An RSA modulus below [`MIN_RSA_BITS`] or above [`MAX_RSA_BITS`].
    #[error("an RSA key must have a modulus of {MIN_RSA_BITS} to {MAX_RSA_BITS} bits, this one has {0}")]
    RsaSize(usize),
    /// An RSA public exponent that is even or below 3.
    #[error("an RSA public exponent must be odd and at least 3")]
    RsaExponent,
    /// A coordinate of the wrong length, or a point that is not uncompressed.
    #[error("an elliptic-curve point must be {0} bytes per coordinate")]
    EcPoint(usize),
    /// An Ed25519 key that is not 32 bytes.
    #[error("an Ed25519 public key is 32 bytes")]
    Ed25519Length,
    /// A shared secret below [`MIN_SECRET_BYTES`] or above [`MAX_SECRET_BYTES`].
    #[error("a shared secret must be {MIN_SECRET_BYTES} to {MAX_SECRET_BYTES} bytes, this one has {0}")]
    SecretLength(usize),
    /// The file holds no key at all.
    #[error("the file holds no public key")]
    NoKey,
}

/// A verification key and the `kid` it answers to, if any.
#[derive(Clone)]
pub struct Key {
    kid: Option<String>,
    material: Material,
}

#[derive(Clone)]
pub(crate) enum Material {
    /// PKCS#1 `RSAPublicKey` DER, the form aws-lc-rs verifies with.
    Rsa(Vec<u8>),
    /// The uncompressed point `0x04 || x || y`.
    Ec {
        curve: Curve,
        point: Vec<u8>,
    },
    Ed25519([u8; 32]),
    Hmac(Vec<u8>),
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Key({:?}, kid {:?})", self.family(), self.kid)
    }
}

impl Key {
    fn new(material: Material) -> Self {
        Self { kid: None, material }
    }

    /// The same key answering to `kid`.
    #[must_use]
    pub fn with_kid(mut self, kid: impl Into<String>) -> Self {
        self.kid = Some(kid.into());
        self
    }

    /// The `kid` this key answers to. A key without one matches any token.
    pub fn kid(&self) -> Option<&str> {
        self.kid.as_deref()
    }

    pub(crate) fn material(&self) -> &Material {
        &self.material
    }

    /// The family of this key.
    pub fn family(&self) -> Family {
        match &self.material {
            Material::Rsa(_) => Family::Rsa,
            Material::Ec { curve, .. } => Family::Ec(*curve),
            Material::Ed25519(_) => Family::Ed25519,
            Material::Hmac(_) => Family::Hmac,
        }
    }

    /// A shared secret for the `HS*` algorithms.
    pub fn from_secret(secret: &[u8]) -> Result<Self, KeyError> {
        if !(MIN_SECRET_BYTES..=MAX_SECRET_BYTES).contains(&secret.len()) {
            return Err(KeyError::SecretLength(secret.len()));
        }
        Ok(Self::new(Material::Hmac(secret.to_vec())))
    }

    /// An RSA public key from its big-endian modulus and exponent (a JWK's `n`
    /// and `e`).
    pub fn from_rsa(modulus: &[u8], exponent: &[u8]) -> Result<Self, KeyError> {
        Self::rsa_checked(&der::encode_rsa_public_key(modulus, exponent))
    }

    fn rsa_checked(pkcs1: &[u8]) -> Result<Self, KeyError> {
        let (modulus, exponent) = der::rsa_public_key(pkcs1).ok_or(KeyError::Malformed)?;
        let bits = modulus.first().map_or(0, |&top| modulus.len() * 8 - top.leading_zeros() as usize);
        if !(MIN_RSA_BITS..=MAX_RSA_BITS).contains(&bits) {
            return Err(KeyError::RsaSize(bits));
        }
        let odd = exponent.last().is_some_and(|&b| b & 1 == 1);
        if !odd || exponent == [1] {
            return Err(KeyError::RsaExponent);
        }
        Ok(Self::new(Material::Rsa(pkcs1.to_vec())))
    }

    /// An elliptic-curve public key from a JWK's `x` and `y`.
    pub fn from_ec(curve: Curve, x: &[u8], y: &[u8]) -> Result<Self, KeyError> {
        let width = curve.coordinate_len();
        if x.len() != width || y.len() != width {
            return Err(KeyError::EcPoint(width));
        }
        let mut point = Vec::with_capacity(1 + 2 * width);
        point.push(4);
        point.extend_from_slice(x);
        point.extend_from_slice(y);
        Ok(Self::new(Material::Ec { curve, point }))
    }

    /// An Ed25519 public key from its 32 bytes.
    pub fn from_ed25519(raw: &[u8]) -> Result<Self, KeyError> {
        let raw: [u8; 32] = raw.try_into().map_err(|_| KeyError::Ed25519Length)?;
        Ok(Self::new(Material::Ed25519(raw)))
    }

    /// A key from the content of a SubjectPublicKeyInfo SEQUENCE.
    fn from_spki(content: &[u8]) -> Result<Self, KeyError> {
        let spki = der::spki(content).ok_or(KeyError::Malformed)?;
        let parameter = spki.parameters;
        match spki.algorithm {
            OID_RSA => match parameter {
                Some((0x05, [])) | None => Self::rsa_checked(spki.key),
                _ => Err(KeyError::Malformed),
            },
            OID_EC => {
                let curve = match parameter {
                    Some((der::OID, OID_P256)) => Curve::P256,
                    Some((der::OID, OID_P384)) => Curve::P384,
                    Some((der::OID, OID_P521)) => Curve::P521,
                    Some((der::OID, _)) => {
                        return Err(KeyError::Unsupported("an elliptic curve other than P-256, P-384, P-521"));
                    }
                    _ => return Err(KeyError::Malformed),
                };
                let width = curve.coordinate_len();
                match spki.key.split_first() {
                    Some((4, xy)) => match xy.split_at_checked(width) {
                        Some((x, y)) => Self::from_ec(curve, x, y),
                        None => Err(KeyError::EcPoint(width)),
                    },
                    _ => Err(KeyError::EcPoint(width)),
                }
            }
            OID_ED25519 if parameter.is_none() => Self::from_ed25519(spki.key),
            _ => Err(KeyError::Unsupported("an algorithm other than RSA, ECDSA P-256/384/521 and Ed25519")),
        }
    }

    /// Every public key a PEM file holds: `PUBLIC KEY` (SubjectPublicKeyInfo),
    /// `RSA PUBLIC KEY` (PKCS#1) and `CERTIFICATE` blocks (the certificate's
    /// key; its dates and signature are not checked, it is a container for the
    /// key the operator configured). A private key is refused by name.
    pub fn from_pem(text: &str) -> Result<Vec<Self>, KeyError> {
        let blocks = pem::blocks(text).map_err(|error| KeyError::Pem(format!("{error:?}")))?;
        let mut keys = Vec::new();
        for block in blocks {
            let key = match block.label.as_str() {
                "PUBLIC KEY" => {
                    let content = Reader::sole(&block.der, der::SEQUENCE).ok_or(KeyError::Malformed)?;
                    Self::from_spki(content)?
                }
                "RSA PUBLIC KEY" => Self::rsa_checked(&block.der)?,
                "CERTIFICATE" => Self::from_spki(der::certificate_spki(&block.der).ok_or(KeyError::Malformed)?)?,
                label if label.contains("PRIVATE KEY") => return Err(KeyError::PrivateKey),
                _ => {
                    return Err(KeyError::Unsupported(
                        "a PEM label other than PUBLIC KEY, RSA PUBLIC KEY, CERTIFICATE",
                    ));
                }
            };
            keys.push(key);
        }
        if keys.is_empty() { Err(KeyError::NoKey) } else { Ok(keys) }
    }
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
