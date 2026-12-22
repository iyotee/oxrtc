//! The harness of what a peer makes a pulled session read once it is
//! established ([`pull_datagrams`], F29 WP2): the engine's own configuration
//! (the codecs and feedback a pull lists) on both sides of an in-memory
//! network, a real ICE and DTLS handshake, then media flowing from the peer
//! while the script drops, duplicates and corrupts the datagrams, injects
//! bytes the peer never sent, asks for pictures and lets time pass.
//!
//! Every input must end in a state the session reports (an error of str0m
//! ends it, as the engine would end it) and never panic, and a step must
//! finish within a bound of outputs: a datagram cannot make str0m produce
//! unbounded work.

// The two sides of the in-memory network are a pair: every index below is 0
// or 1 into an array of two.
#![allow(clippy::indexing_slicing)]

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use oxrtc_core::{Codec, MediaKind, PeerMedia};
use str0m::change::{SdpAnswer, SdpOffer};
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind as RtcKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, Rtc};

use super::offer::{answer_config, offer_config};

/// Outputs one step may produce before it is a defect.
const STEP_BOUND: usize = 4000;
/// Script operations read from one input.
const MAX_OPS: usize = 300;

struct Net {
    sides: [Rtc; 2],
    addrs: [SocketAddr; 2],
    mids: [Mid; 2],
    now: Instant,
    dead: bool,
}

/// What the script does to a datagram on its way: keep it (possibly changed)
/// or drop it.
type Fate<'a> = &'a mut dyn FnMut(&mut Vec<u8>) -> bool;

impl Net {
    fn new() -> Result<Self, String> {
        let now = Instant::now();
        let media = [
            PeerMedia::recv(MediaKind::Video, vec![Codec::H264]),
            PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus]),
        ];
        let addrs: [SocketAddr; 2] =
            ["192.0.2.1:5000".parse().map_err(|_| "addr")?, "192.0.2.2:5000".parse().map_err(|_| "addr")?];
        let mut a = offer_config(&media).map_err(|e| e.to_string())?.set_ice_lite(false).build(now);
        a.add_local_candidate(Candidate::host(addrs[0], "udp").map_err(|e| e.to_string())?);
        let mut api = a.sdp_api();
        let video = api.add_media(RtcKind::Video, Direction::RecvOnly, None, None, None);
        let audio = api.add_media(RtcKind::Audio, Direction::RecvOnly, None, None, None);
        let (offer, pending) = api.apply().ok_or("no offer")?;
        let mut b = answer_config().set_ice_lite(false).build(now);
        b.add_local_candidate(Candidate::host(addrs[1], "udp").map_err(|e| e.to_string())?);
        let offer = SdpOffer::from_sdp_string(&offer.to_sdp_string()).map_err(|e| e.to_string())?;
        let answer = b.sdp_api().accept_offer(offer).map_err(|e| e.to_string())?;
        let answer = SdpAnswer::from_sdp_string(&answer.to_sdp_string()).map_err(|e| e.to_string())?;
        a.sdp_api().accept_answer(pending, answer).map_err(|e| e.to_string())?;
        let mut net = Self { sides: [a, b], addrs, mids: [video, audio], now, dead: false };
        for _ in 0..300 {
            net.tick(Duration::from_millis(20))?;
            if net.sides.iter().all(Rtc::is_connected) {
                return Ok(net);
            }
        }
        Err("the in-memory handshake did not connect".into())
    }

    /// Runs both sides until neither has anything to send, each datagram
    /// meeting `fate`.
    fn pump(&mut self, fate: Fate<'_>) -> Result<(), String> {
        let mut work = 0;
        let mut inbox: Vec<(usize, Vec<u8>)> = Vec::new();
        loop {
            for (i, rtc) in self.sides.iter_mut().enumerate() {
                loop {
                    work += 1;
                    if work > STEP_BOUND {
                        return Err(format!("a step produced more than {STEP_BOUND} outputs"));
                    }
                    match rtc.poll_output() {
                        Ok(Output::Timeout(_)) => break,
                        Ok(Output::Transmit(t)) => {
                            let mut data = t.contents.to_vec();
                            if fate(&mut data) {
                                inbox.push((1 - i, data));
                            }
                        }
                        Ok(Output::Event(_)) => {}
                        Err(_) => {
                            self.dead = true;
                            return Ok(());
                        }
                    }
                }
            }
            if inbox.is_empty() {
                return Ok(());
            }
            for (to, data) in inbox.drain(..) {
                let Ok(contents) = data.as_slice().try_into() else { continue };
                let (source, destination) = (self.addrs[1 - to], self.addrs[to]);
                let input = Input::Receive(self.now, Receive { proto: Protocol::Udp, source, destination, contents });
                if self.sides[to].handle_input(input).is_err() {
                    self.dead = true;
                    return Ok(());
                }
            }
        }
    }

    fn tick(&mut self, by: Duration) -> Result<(), String> {
        self.now += by;
        for rtc in &mut self.sides {
            if rtc.handle_input(Input::Timeout(self.now)).is_err() {
                self.dead = true;
                return Ok(());
            }
        }
        self.pump(&mut |_| true)
    }

    /// The peer writes `payload` on line `line` (0 picture, 1 sound).
    fn write(&mut self, line: usize, time: u64, payload: Vec<u8>) {
        let Some(mid) = self.mids.get(line).copied() else { return };
        let Some(writer) = self.sides[1].writer(mid) else { return };
        let Some(pt) = writer.payload_params().next().map(|p| p.pt()) else { return };
        let rate = if line == 0 { Frequency::NINETY_KHZ } else { Frequency::FORTY_EIGHT_KHZ };
        let _ = writer.write(pt, self.now, MediaTime::new(time, rate), payload);
    }
}

/// Whatever `data` scripts: media from the peer carried well, dropped,
/// corrupted or doubled, bytes the peer never sent, requests for a picture,
/// time (see the module).
pub fn pull_datagrams(data: &[u8]) -> Result<(), String> {
    let mut net = Net::new()?;
    let mut time = 1_000_000u64;
    let mut rest = data;
    for _ in 0..MAX_OPS {
        let Some((&op, tail)) = rest.split_first() else { break };
        let (arg, tail) = tail.split_first().map_or((0, tail), |(a, t)| (*a, t));
        let (chunk, tail) = tail.split_at(usize::from(arg % 48).min(tail.len()));
        rest = tail;
        if net.dead {
            break;
        }
        match op % 6 {
            0 | 1 => {
                time += 3000;
                let line = usize::from(op % 6);
                let payload = if line == 0 { [&[0u8, 0, 0, 1, 0x65][..], chunk].concat() } else { chunk.to_vec() };
                net.write(line, time, payload);
                let (mut seen, mode) = (0usize, arg % 4);
                net.pump(&mut |bytes| {
                    seen += 1;
                    match mode {
                        1 => {
                            let at = usize::from(arg) % bytes.len().max(1);
                            if let Some(byte) = bytes.get_mut(at) {
                                *byte ^= arg | 1;
                            }
                            true
                        }
                        2 => seen % 3 != 0,
                        _ => true,
                    }
                })?;
            }
            2 => {
                let Ok(contents) = chunk.try_into() else { continue };
                let (source, destination) = (net.addrs[1], net.addrs[0]);
                let input = Input::Receive(net.now, Receive { proto: Protocol::Udp, source, destination, contents });
                if net.sides[0].handle_input(input).is_err() {
                    break;
                }
                net.pump(&mut |_| true)?;
            }
            3 => net.tick(Duration::from_millis(u64::from(arg) * 10 + 1))?,
            _ => {
                let kind = if op % 6 == 4 { KeyframeRequestKind::Pli } else { KeyframeRequestKind::Fir };
                if let Some(mut writer) = net.sides[0].writer(net.mids[0]) {
                    let _ = writer.request_keyframe(None, kind);
                }
                net.pump(&mut |_| true)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_with_a_script_of_nothing_connects_and_ends_cleanly() {
        assert_eq!(pull_datagrams(&[]), Ok(()));
    }

    #[test]
    fn media_that_is_carried_dropped_and_corrupted_never_breaks_a_step() {
        let mut script = Vec::new();
        for n in 0..60u8 {
            script.extend_from_slice(&[n % 2, n, 1, 2, 3, 4, 5, 6, 7, 8]);
            script.extend_from_slice(&[3, 5, 4, 0, 5, 0]);
        }
        assert_eq!(pull_datagrams(&script), Ok(()));
    }
}
