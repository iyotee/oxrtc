//! The server's side: `S0` for `C0`, `S1` and `S2` for `C1`, then `C2`.

use super::digest::{self, DIGEST, Side};
use super::{Collect, Form, HandshakeError, VERSION, check_version, first_packet, peer_version, random};

/// The version a digest `S1` states: Flash Media Server 4.5.0.1. A client
/// verifies the digest of an `S1` whose first version byte is 3 or more.
const SERVER_VERSION: [u8; 4] = [4, 5, 0, 1];

#[derive(Debug)]
enum State {
    C0,
    C1(Collect),
    /// Waiting for `C2`; the digest of our `S1`, when it carries one.
    C2(Collect, Option<[u8; DIGEST]>),
    Done,
}

/// A server's handshake with one client.
///
/// Feed [`advance`](Self::advance) what was read; once
/// [`is_done`](Self::is_done), the bytes it did not take are the chunk
/// stream's. It reads 3073 bytes at most and writes 3073 bytes at most.
#[derive(Debug)]
pub struct ServerHandshake {
    state: State,
    time: u32,
    form: Form,
    signature_verified: Option<bool>,
}

impl ServerHandshake {
    /// A handshake whose `S1` states `time` (any value: milliseconds of the
    /// caller's clock).
    #[must_use]
    pub fn new(time: u32) -> Self {
        Self { state: State::C0, time, form: Form::Plain, signature_verified: None }
    }

    /// Takes what belongs to the handshake from the front of `input` and
    /// appends what is to be sent to `out`. Returns how many bytes it took.
    ///
    /// # Errors
    ///
    /// The peer is not an RTMP client, or asks for RTMPE: close.
    pub fn advance(&mut self, mut input: &[u8], out: &mut Vec<u8>) -> Result<usize, HandshakeError> {
        let given = input.len();
        loop {
            match &mut self.state {
                State::C0 => {
                    let Some((&version, rest)) = input.split_first() else { break };
                    input = rest;
                    check_version(version)?;
                    // At once: a client may wait for it before it sends `C1`.
                    out.push(VERSION);
                    self.state = State::C1(Collect::new());
                }
                State::C1(c1) => {
                    if !c1.take(&mut input) {
                        break;
                    }
                    let client = match peer_version(&c1.bytes) {
                        [0, 0, 0, 0] => None,
                        _ => digest::find(&c1.bytes, Side::Client),
                    };
                    let ours = match client {
                        Some((scheme, theirs)) => {
                            let mut s1 = first_packet(self.time, SERVER_VERSION)?;
                            let ours = digest::sign(&mut s1, scheme, Side::Server);
                            let mut s2 = first_packet(0, [0; 4])?;
                            random(s2.as_mut_slice())?;
                            digest::sign_reply(&mut s2, Side::Server, &theirs);
                            out.extend_from_slice(s1.as_slice());
                            out.extend_from_slice(s2.as_slice());
                            self.form = Form::Digest(scheme);
                            Some(ours)
                        }
                        None => {
                            let s1 = first_packet(self.time, [0; 4])?;
                            out.extend_from_slice(s1.as_slice());
                            // The echo, byte for byte: the strictest clients
                            // compare all of it.
                            out.extend_from_slice(c1.bytes.as_slice());
                            None
                        }
                    };
                    self.state = State::C2(Collect::new(), ours);
                }
                State::C2(c2, ours) => {
                    if !c2.take(&mut input) {
                        break;
                    }
                    // Reported, never refused: clients echo `S1` with fields
                    // changed, and nothing rests on it.
                    self.signature_verified =
                        ours.as_ref().map(|ours| digest::reply_verifies(&c2.bytes, Side::Client, ours));
                    self.state = State::Done;
                }
                State::Done => break,
            }
        }
        Ok(given - input.len())
    }

    /// Whether `C2` has been read.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// The form the client used, known once `C1` has been read.
    #[must_use]
    pub fn form(&self) -> Form {
        self.form
    }

    /// For a digest handshake that is done: whether `C2` answered our digest.
    #[must_use]
    pub fn signature_verified(&self) -> Option<bool> {
        self.signature_verified
    }
}
