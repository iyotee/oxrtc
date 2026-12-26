//! The client's side: `C0` and `C1` at once, `C2` for `S1`, then `S2`.

use super::digest::{self, DIGEST, Scheme, Side};
use super::{Collect, Form, HandshakeError, VERSION, check_version, first_packet, peer_version};

/// The version a digest `C1` states: Flash Player 9.0.124.2.
const CLIENT_VERSION: [u8; 4] = [0x80, 0x00, 0x07, 0x02];

#[derive(Debug)]
enum State {
    S0,
    S1(Collect),
    S2(Collect),
    Done,
}

/// A client's handshake with one server.
///
/// [`start`](Self::plain) hands back `C0 C1`; feed [`advance`](Self::advance)
/// what is read. It reads 3073 bytes at most and writes 3073 bytes at most.
/// A caller whose server refuses the plain form connects again and asks for
/// the digest form ([`digest`](Self::digest)).
#[derive(Debug)]
pub struct ClientHandshake {
    state: State,
    /// The digest of our `C1`, when it carries one.
    ours: Option<[u8; DIGEST]>,
    server: Form,
    signature_verified: Option<bool>,
}

impl ClientHandshake {
    /// The plain handshake, with `C0 C1` appended to `out`. `time` is any
    /// value: milliseconds of the caller's clock.
    ///
    /// # Errors
    ///
    /// No random bytes.
    pub fn plain(time: u32, out: &mut Vec<u8>) -> Result<Self, HandshakeError> {
        let c1 = first_packet(time, [0; 4])?;
        Ok(Self::start(c1.as_slice(), None, out))
    }

    /// The digest handshake, with `C0 C1` appended to `out`.
    ///
    /// # Errors
    ///
    /// No random bytes.
    pub fn digest(time: u32, scheme: Scheme, out: &mut Vec<u8>) -> Result<Self, HandshakeError> {
        let mut c1 = first_packet(time, CLIENT_VERSION)?;
        let ours = digest::sign(&mut c1, scheme, Side::Client);
        Ok(Self::start(c1.as_slice(), Some(ours), out))
    }

    fn start(c1: &[u8], ours: Option<[u8; DIGEST]>, out: &mut Vec<u8>) -> Self {
        out.push(VERSION);
        out.extend_from_slice(c1);
        Self { state: State::S0, ours, server: Form::Plain, signature_verified: None }
    }

    /// Takes what belongs to the handshake from the front of `input` and
    /// appends what is to be sent to `out`. Returns how many bytes it took.
    ///
    /// # Errors
    ///
    /// The peer is not an RTMP server, or asks for RTMPE: close.
    pub fn advance(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Result<usize, HandshakeError> {
        let given = input.len();
        loop {
            match &mut self.state {
                State::S0 => {
                    let Some((&version, rest)) = input.split_first() else { break };
                    input = rest;
                    check_version(version)?;
                    self.state = State::S1(Collect::new());
                }
                State::S1(s1) => {
                    if !s1.take(&mut input) {
                        break;
                    }
                    // A server that does not know the digest form answers in
                    // the plain one (go2rtc, MediaMTX): echo what it sent.
                    let theirs = match (self.ours, peer_version(&s1.bytes)) {
                        (None, _) | (_, [0, 0, 0, 0]) => None,
                        (Some(_), _) => digest::find(&s1.bytes, Side::Server),
                    };
                    match theirs {
                        Some((scheme, theirs)) => {
                            let mut c2 = first_packet(0, [0; 4])?;
                            super::random(c2.as_mut_slice())?;
                            digest::sign_reply(&mut c2, Side::Client, &theirs);
                            out.extend_from_slice(c2.as_slice());
                            self.server = Form::Digest(scheme);
                        }
                        None => out.extend_from_slice(s1.bytes.as_slice()),
                    }
                    self.state = State::S2(Collect::new());
                }
                State::S2(s2) => {
                    if !s2.take(&mut input) {
                        break;
                    }
                    self.signature_verified = match (self.server, &self.ours) {
                        (Form::Digest(_), Some(ours)) => Some(digest::reply_verifies(&s2.bytes, Side::Server, ours)),
                        _ => None,
                    };
                    self.state = State::Done;
                }
                State::Done => break,
            }
        }
        Ok(given - input.len())
    }

    /// Whether `S2` has been read.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// The form the server answered in, known once `S1` has been read.
    #[must_use]
    pub fn server_form(&self) -> Form {
        self.server
    }

    /// For a digest handshake that is done: whether `S2` answered our digest.
    #[must_use]
    pub fn signature_verified(&self) -> Option<bool> {
        self.signature_verified
    }
}
