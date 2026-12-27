//! The little of DER that finding a public key needs: walk a
//! SubjectPublicKeyInfo, or the one inside an X.509 certificate, and hand back
//! the algorithm and the key bytes. Definite lengths only, every read checked.

/// A DER reader over a byte slice.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    bytes: &'a [u8],
}

pub const SEQUENCE: u8 = 0x30;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OID: u8 = 0x06;
/// `[0]` explicit, the certificate's version.
pub const CONTEXT_0: u8 = 0xa0;

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The next element as `(tag, content)`, or `None` when the bytes end
    /// early, the length is indefinite or longer than four bytes, or it runs
    /// past the end.
    pub fn read(&mut self) -> Option<(u8, &'a [u8])> {
        let (&tag, rest) = self.bytes.split_first()?;
        let (&first, rest) = rest.split_first()?;
        let (len, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let count = usize::from(first & 0x7f);
            if count == 0 || count > 4 {
                return None;
            }
            let digits = rest.get(..count)?;
            let len = digits.iter().fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
            (len, rest.get(count..)?)
        };
        let content = rest.get(..len)?;
        self.bytes = rest.get(len..)?;
        Some((tag, content))
    }

    /// The only element, which must carry `tag`: nothing may follow it.
    pub fn sole(bytes: &'a [u8], tag: u8) -> Option<&'a [u8]> {
        let mut reader = Self::new(bytes);
        let content = reader.expect(tag)?;
        reader.is_empty().then_some(content)
    }

    /// The next element, which must carry `tag`.
    pub fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        match self.read()? {
            (found, content) if found == tag => Some(content),
            _ => None,
        }
    }
}

/// A SubjectPublicKeyInfo taken apart.
pub struct Spki<'a> {
    /// The algorithm's object identifier, contents only.
    pub algorithm: &'a [u8],
    /// The algorithm's parameters when it has any: an object identifier for an
    /// elliptic curve, `NULL` for RSA.
    pub parameters: Option<(u8, &'a [u8])>,
    /// The key bits (the BIT STRING without its unused-bits byte).
    pub key: &'a [u8],
}

/// Reads the content of a SubjectPublicKeyInfo SEQUENCE.
pub fn spki(content: &[u8]) -> Option<Spki<'_>> {
    let mut outer = Reader::new(content);
    let algorithm_sequence = outer.expect(SEQUENCE)?;
    let bits = outer.expect(BIT_STRING)?;
    if !outer.is_empty() {
        return None;
    }
    let mut algorithm = Reader::new(algorithm_sequence);
    let oid = algorithm.expect(OID)?;
    let parameters = if algorithm.is_empty() { None } else { Some(algorithm.read()?) };
    if !algorithm.is_empty() {
        return None;
    }
    let (&unused, key) = bits.split_first()?;
    if unused != 0 {
        return None;
    }
    Some(Spki { algorithm: oid, parameters, key })
}

/// The SubjectPublicKeyInfo content of an X.509 certificate (the whole
/// certificate's DER in, its public key out). Validity dates and signatures
/// are not looked at: the certificate is a container for a key the operator
/// configured, as `public_key_file` says.
pub fn certificate_spki(der: &[u8]) -> Option<&[u8]> {
    let certificate = Reader::sole(der, SEQUENCE)?;
    let mut tbs = Reader::new(Reader::new(certificate).expect(SEQUENCE)?);
    let mut next = tbs.read()?;
    if next.0 == CONTEXT_0 {
        next = tbs.read()?; // the serial number
    }
    if next.0 != INTEGER {
        return None;
    }
    // signature algorithm, issuer, validity, subject
    for _ in 0..4 {
        tbs.expect(SEQUENCE)?;
    }
    tbs.expect(SEQUENCE)
}

/// The modulus and exponent of a PKCS#1 `RSAPublicKey`, leading zero bytes
/// removed.
pub fn rsa_public_key(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut sequence = Reader::new(Reader::sole(der, SEQUENCE)?);
    let modulus = strip_zeros(sequence.expect(INTEGER)?);
    let exponent = strip_zeros(sequence.expect(INTEGER)?);
    sequence.is_empty().then_some((modulus, exponent))
}

fn strip_zeros(mut bytes: &[u8]) -> &[u8] {
    while let [0, rest @ ..] = bytes {
        bytes = rest;
    }
    bytes
}

/// A PKCS#1 `RSAPublicKey` from a big-endian modulus and exponent (the JWK's
/// `n` and `e`).
pub fn encode_rsa_public_key(modulus: &[u8], exponent: &[u8]) -> Vec<u8> {
    let mut body = integer(modulus);
    body.extend(integer(exponent));
    let mut out = vec![SEQUENCE];
    out.extend(length(body.len()));
    out.extend(body);
    out
}

fn integer(value: &[u8]) -> Vec<u8> {
    let value = strip_zeros(value);
    let pad = value.first().is_none_or(|&b| b >= 0x80);
    let mut out = vec![INTEGER];
    out.extend(length(value.len() + usize::from(pad)));
    if pad {
        out.push(0);
    }
    out.extend(value);
    out
}

fn length(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else {
        let bytes: Vec<u8> = len.to_be_bytes().iter().copied().skip_while(|&b| b == 0).collect();
        let mut out = vec![0x80 | bytes.len() as u8];
        out.extend(bytes);
        out
    }
}

#[cfg(test)]
#[path = "der_tests.rs"]
mod tests;
