//! The handshake: `C0 C1 C2` from the client, `S0 S1 S2` from the server.
//!
//! `C0`/`S0` are one byte, the version, 3. `C1`, `S1`, `C2` and `S2` are 1536
//! bytes: a time, four more bytes and 1528 bytes of filler. Two forms exist.
//!
//! In the **plain** form of the 1.0 specification the second four bytes are
//! zero and `C2`/`S2` are the echo of `S1`/`C1`.
//!
//! In the **digest** form that Flash Player 9 introduced, the second four bytes
//! are the sender's version (not zero), and `C1`/`S1` carry an HMAC-SHA256 of
//! themselves ([`digest`]); `C2`/`S2` are then signed with a key derived from
//! the peer's digest. FFmpeg's client sends this form.
//!
//! A server answers in the form of what it was sent: the digest form only for
//! a `C1` whose digest verifies. Nothing in the handshake protects anything
//! (its keys are published and the connection is not encrypted), so a `C2` or
//! `S2` that does not verify is reported and never refused.

mod client;
pub(crate) mod digest;
mod server;
#[cfg(test)]
#[path = "handshake/handshake_tests.rs"]
mod tests;

pub use client::ClientHandshake;
pub use digest::Scheme;
pub use server::ServerHandshake;

/// The version byte of RTMP.
pub const VERSION: u8 = 3;

/// The size of `C1`, `S1`, `C2` and `S2`.
pub const PACKET: usize = 1536;

/// What one side of a handshake reads, and what it writes: a version byte and
/// two packets.
pub const SIDE_BYTES: usize = 1 + 2 * PACKET;

/// Which of the two handshakes a peer used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The 1.0 specification's: no digest, `C2`/`S2` echo `S1`/`C1`.
    Plain,
    /// Flash Player 9's: signed with HMAC-SHA256.
    Digest(Scheme),
}

/// Why a handshake cannot go on. The connection is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandshakeError {
    /// The peer asked for one of Adobe's encrypted variants, which neither
    /// this server nor go2rtc nor MediaMTX speaks.
    #[error("RTMPE (encrypted RTMP, handshake version {0}) is not supported")]
    Encrypted(u8),
    /// The first byte is not the version of RTMP: not an RTMP peer.
    #[error("not an RTMP handshake: version byte {0}")]
    Version(u8),
    /// The system's random generator failed.
    #[error("no random bytes for the handshake")]
    Random,
}

/// The version byte of the peer, checked.
fn check_version(byte: u8) -> Result<(), HandshakeError> {
    match byte {
        VERSION => Ok(()),
        // RTMPE, and its XTEA and Blowfish variants.
        6 | 8 | 9 => Err(HandshakeError::Encrypted(byte)),
        other => Err(HandshakeError::Version(other)),
    }
}

/// Random bytes into `out`.
fn random(out: &mut [u8]) -> Result<(), HandshakeError> {
    aws_lc_rs::rand::fill(out).map_err(|_| HandshakeError::Random)
}

/// A `C1` or `S1`: the time, the four bytes of `version`, random filler.
fn first_packet(time: u32, version: [u8; 4]) -> Result<Box<[u8; PACKET]>, HandshakeError> {
    let mut packet = Box::new([0u8; PACKET]);
    let (head, filler) = packet.split_at_mut(8);
    let (time_field, version_field) = head.split_at_mut(4);
    time_field.copy_from_slice(&time.to_be_bytes());
    version_field.copy_from_slice(&version);
    random(filler)?;
    Ok(packet)
}

/// The four bytes after the time of a `C1` or `S1`: zero in the plain form.
fn peer_version(packet: &[u8; PACKET]) -> [u8; 4] {
    packet.get(4..8).and_then(|v| v.try_into().ok()).unwrap_or_default()
}

/// Bytes of one packet collected over several reads.
#[derive(Debug)]
struct Collect {
    have: usize,
    bytes: Box<[u8; PACKET]>,
}

impl Collect {
    fn new() -> Self {
        Self { have: 0, bytes: Box::new([0u8; PACKET]) }
    }

    /// Takes from the front of `input` what the packet still lacks; true once
    /// it is whole.
    fn take(&mut self, input: &mut &[u8]) -> bool {
        let (taken, rest) = input.split_at(input.len().min(PACKET - self.have));
        if let Some(to) = self.bytes.get_mut(self.have..self.have + taken.len()) {
            to.copy_from_slice(taken);
        }
        self.have += taken.len();
        *input = rest;
        self.have == PACKET
    }
}
