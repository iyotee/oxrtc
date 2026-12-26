//! The digests of the Flash Player 9+ handshake, as the published description
//! of it gives them.
//!
//! The 1528 bytes after the time and the version of a `C1`/`S1` are two blocks
//! of 764 bytes, a key block and a digest block, in either order ([`Scheme`]).
//! A digest block starts with four bytes whose sum, modulo 728, says where in
//! the block its 32-byte digest stands. The digest is the HMAC-SHA256 of the
//! other 1504 bytes of the packet, keyed with the first 30 bytes of the
//! player's key (a client) or the first 36 of the media server's (a server).
//!
//! `C2`/`S2` are 1504 random bytes and their HMAC-SHA256, keyed with the HMAC
//! of the peer's digest under the sender's whole key.

use aws_lc_rs::hmac;

use super::PACKET;

/// The length of a digest.
pub const DIGEST: usize = 32;

/// What a digest block adds to the position its first four bytes give.
const BLOCK_SPAN: usize = 728;

/// The 32 bytes both published keys end with.
const KEY_TAIL: [u8; 32] = [
    0xf0, 0xee, 0xc2, 0x4a, 0x80, 0x68, 0xbe, 0xe8, 0x2e, 0x00, 0xd0, 0xd1, 0x02, 0x9e, 0x7e, 0x57, 0x6e, 0xec, 0x5d,
    0x2d, 0x29, 0x80, 0x6f, 0xab, 0x93, 0xb8, 0xe6, 0x36, 0xcf, 0xeb, 0x31, 0xae,
];

/// The name in the client's key.
const PLAYER: &[u8] = b"Genuine Adobe Flash Player 001";
/// The name in the server's key.
const SERVER: &[u8] = b"Genuine Adobe Flash Media Server 001";

/// Which end of the handshake a digest is written by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Client,
    Server,
}

impl Side {
    /// The text of this side's key: what signs its `C1`/`S1`.
    fn name(self) -> &'static [u8] {
        match self {
            Self::Client => PLAYER,
            Self::Server => SERVER,
        }
    }

    /// This side's whole key: what signs its `C2`/`S2`.
    fn key(self) -> Vec<u8> {
        [self.name(), &KEY_TAIL].concat()
    }
}

/// Where the digest block of a `C1` or `S1` stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Right after the version, at byte 8: what FFmpeg's client sends.
    DigestFirst,
    /// After the key block, at byte 772.
    KeyFirst,
}

impl Scheme {
    /// Both, in the order they are looked for.
    pub const ALL: [Self; 2] = [Self::DigestFirst, Self::KeyFirst];

    fn block(self) -> usize {
        match self {
            Self::DigestFirst => 8,
            Self::KeyFirst => 772,
        }
    }

    /// Where the digest of `packet` stands under this scheme: between 12 and
    /// 739, or between 776 and 1503.
    pub(crate) fn position(self, packet: &[u8; PACKET]) -> usize {
        let block = self.block();
        let sum: usize = packet.iter().skip(block).take(4).map(|&b| usize::from(b)).sum();
        block + 4 + sum % BLOCK_SPAN
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; DIGEST] {
    let mut context = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    for part in parts {
        context.update(part);
    }
    let mut out = [0u8; DIGEST];
    for (to, from) in out.iter_mut().zip(context.sign().as_ref()) {
        *to = *from;
    }
    out
}

/// The digest `packet` should carry at the place `scheme` gives.
fn expected(packet: &[u8; PACKET], at: usize, side: Side) -> [u8; DIGEST] {
    let (before, rest) = packet.split_at(at.min(PACKET));
    let after = rest.get(DIGEST..).unwrap_or_default();
    mac(side.name(), &[before, after])
}

/// Writes the digest of `packet` into it and returns it.
pub(crate) fn sign(packet: &mut [u8; PACKET], scheme: Scheme, side: Side) -> [u8; DIGEST] {
    let at = scheme.position(packet);
    let digest = expected(packet, at, side);
    if let Some(to) = packet.get_mut(at..at + DIGEST) {
        to.copy_from_slice(&digest);
    }
    digest
}

/// The scheme and digest of a `C1`/`S1` that `side` signed, when it is one.
pub(crate) fn find(packet: &[u8; PACKET], side: Side) -> Option<(Scheme, [u8; DIGEST])> {
    Scheme::ALL.into_iter().find_map(|scheme| {
        let at = scheme.position(packet);
        let digest = expected(packet, at, side);
        (packet.get(at..at + DIGEST) == Some(digest.as_slice())).then_some((scheme, digest))
    })
}

/// Signs `packet` as the `C2`/`S2` of `side`, answering a peer whose `S1`/`C1`
/// carried `peer`: its last 32 bytes become the signature of the others.
pub(crate) fn sign_reply(packet: &mut [u8; PACKET], side: Side, peer: &[u8; DIGEST]) {
    let key = mac(&side.key(), &[peer]);
    let (body, signature) = packet.split_at_mut(PACKET - DIGEST);
    signature.copy_from_slice(&mac(&key, &[body]));
}

/// Whether `packet` is the `C2`/`S2` that `side` should answer our digest
/// `ours` with.
pub(crate) fn reply_verifies(packet: &[u8; PACKET], side: Side, ours: &[u8; DIGEST]) -> bool {
    let key = mac(&side.key(), &[ours]);
    let (body, signature) = packet.split_at(PACKET - DIGEST);
    mac(&key, &[body]) == signature
}
