//! AC-3 (RFC 4184) and E-AC-3 (RFC 4598) in RTP: a 2-byte header, then whole
//! syncframes or a piece of one.
//!
//! AC-3's header is `MBZ(6) FT(2) NF(8)`: type 0 whole frames, 1 and 2 the
//! first piece of a frame, 3 a later one. E-AC-3's is `MBZ(7) F(1) NF(8)`:
//! 0 whole frames, 1 a piece. A frame cut across packets is put back (a sender
//! may also cut several frames at once, as MediaMTX's does: every whole frame in
//! what is held goes out); a loss drops the piece held and the frame it
//! belonged to is the only thing lost. The clock is the sample rate, so each frame is
//! 1536 ticks (an E-AC-3 access unit 256 per block), dated by [`SampleClock`].
//!
//! An E-AC-3 output frame is an access unit: an independent frame of
//! substream 0 and the frames that depend on it or belong to other programs,
//! as `dec3` and an MP4 sample want it. An access unit is let go when the next
//! one begins, so the last of a stream stays held.

use bytes::Bytes;
use oxrtc_codec::ac3::{self, Eac3Frame, Syncframe};
use oxrtc_core::{Codec, CodecParams};

use super::clock::SampleClock;
use super::{Built, Entry, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The registry row.
pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Ac3, Codec::Eac3], build };

/// A frame is at most 2 KiB for AC-3 and 4 KiB for E-AC-3; a piece held past this is garbage.
const MAX_HELD: usize = 8 * 1024;

fn build(spec: &DepacketizerSpec) -> Option<Built> {
    let eac3 = match spec.encoding.as_str() {
        "ac3" => false,
        "eac3" => true,
        _ => return None,
    };
    Some(Ok(Box::new(Ac3Es { eac3, clock_rate: spec.clock_rate.get(), ..Ac3Es::default() })))
}

/// An E-AC-3 access unit being collected.
struct Unit {
    pts: i64,
    bytes: Vec<u8>,
    frames: Vec<Eac3Frame>,
}

#[derive(Default)]
struct Ac3Es {
    eac3: bool,
    clock_rate: u32,
    clock: SampleClock,
    held: Vec<u8>,
    held_pts: Option<i64>,
    params: CodecParams,
    announce: bool,
    open: Option<Unit>,
}

impl Ac3Es {
    fn set_params(&mut self, params: Option<CodecParams>) {
        if let Some(params) = params
            && params != self.params
        {
            self.params = params;
            self.announce = true;
        }
    }

    fn put(&mut self, pts: i64, data: Bytes, out: &mut Vec<Depacketized>) {
        out.push(Depacketized { pts, keyframe: true, data, new_parameters: std::mem::take(&mut self.announce) });
    }

    /// One syncframe of the family; `ts` dates it when it is the first of its packet.
    fn frame(&mut self, bytes: &[u8], frame: Syncframe, ts: Option<i64>, out: &mut Vec<Depacketized>) {
        match frame {
            Syncframe::Ac3(f) if !self.eac3 => {
                self.set_params(f.params().ok());
                let pts = self.clock.stamp(ts, ac3::AC3_SAMPLES, f.sample_rate(), self.clock_rate);
                self.put(pts, Bytes::copy_from_slice(bytes), out);
            }
            Syncframe::Eac3(f) if self.eac3 => self.eac3_frame(bytes, f, ts, out),
            _ => {}
        }
    }

    fn eac3_frame(&mut self, bytes: &[u8], f: Eac3Frame, ts: Option<i64>, out: &mut Vec<Depacketized>) {
        let begins = f.stream_type != 1 && f.substream == 0;
        if begins {
            self.release(out);
            let pts = self.clock.stamp(ts, f.samples(), f.sample_rate, self.clock_rate);
            self.open = Some(Unit { pts, bytes: Vec::new(), frames: Vec::new() });
        }
        if let Some(unit) = &mut self.open {
            unit.bytes.extend_from_slice(bytes);
            unit.frames.push(f);
        }
    }

    /// Lets the access unit being collected go.
    fn release(&mut self, out: &mut Vec<Depacketized>) {
        let Some(unit) = self.open.take() else { return };
        self.set_params(ac3::eac3_params(&unit.frames).and_then(Result::ok));
        self.put(unit.pts, Bytes::from(unit.bytes), out);
    }

    /// Takes the bytes of a packet. `start` says they begin at a frame (a whole-frames
    /// packet or the first piece of one), otherwise they continue the piece held. Every
    /// whole frame in what is held goes out; what follows the last one is the start of a
    /// frame that goes on in the next packet, and is kept when `keep` says it may be.
    fn feed(&mut self, data: &[u8], start: bool, keep: bool, ts: i64, out: &mut Vec<Depacketized>) {
        if start {
            self.held.clear();
            self.held_pts = Some(ts);
        } else if self.held.is_empty() {
            return;
        }
        self.held.extend_from_slice(data);
        let buffer = std::mem::take(&mut self.held);
        let found = ac3::split(&buffer);
        let mut end = 0;
        for (n, one) in found.iter().enumerate() {
            let len = one.frame.len();
            let Some(bytes) = buffer.get(one.offset..one.offset + len) else { break };
            self.frame(bytes, one.frame, if n == 0 { self.held_pts } else { None }, out);
            end = one.offset + len;
        }
        let rest = buffer.get(end..).unwrap_or_default();
        if keep && rest.starts_with(&ac3::SYNC) && rest.len() <= MAX_HELD {
            self.held = rest.to_vec();
            // A frame that begins after others in this packet is dated by the count.
            if !found.is_empty() {
                self.held_pts = None;
            }
        }
    }
}

impl FrameRtp for Ac3Es {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let Some(&[first, _frames]) = packet.payload.first_chunk::<2>() else {
            return Err("AC-3 payload shorter than its header".to_owned());
        };
        let data = packet.payload.get(2..).unwrap_or_default();
        if packet.loss > 0 {
            self.held.clear();
        }
        let ts = packet.elapsed;
        if self.eac3 {
            if first & 1 == 0 {
                self.feed(data, true, false, ts, out);
            } else {
                let initial = self.held.is_empty() && data.starts_with(&ac3::SYNC);
                self.feed(data, initial, true, ts, out);
            }
        } else {
            match first & 3 {
                0 => self.feed(data, true, false, ts, out),
                kind => self.feed(data, kind != 3, true, ts, out),
            }
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.params.clone()
    }

    fn pending(&self) -> usize {
        self.held.len() + self.open.as_ref().map_or(0, |u| u.bytes.len())
    }

    fn reset(&mut self) {
        self.held.clear();
        self.open = None;
        self.clock.reset();
    }
}
