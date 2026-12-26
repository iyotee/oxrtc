//! MPEG audio in RTP (MPA, RFC 2250 section 3.5, static type 14): a 4-byte
//! header whose last two bytes are the fragmentation offset, then whole frames
//! (several to a packet) or a piece of one.
//!
//! A frame cut across packets is put back when the next packet's offset says
//! it continues the bytes held; anything else drops the bytes held and the
//! frame is the only thing lost (sound has no pictures to wait for). The
//! frames are the output, one per MPEG audio frame, each dated by
//! [`SampleClock`].

use bytes::Bytes;
use oxrtc_codec::mpa::{self, Header};
use oxrtc_core::{Codec, CodecParams};

use super::clock::SampleClock;
use super::{Built, Entry, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The registry row.
pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::MpegAudio], build };

/// The longest frame the standard allows is under 3 KB; a held piece past this is garbage.
const MAX_HELD: usize = 8 * 1024;

fn build(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.encoding == "mpa")
        .then(|| Ok(Box::new(MpaEs { clock_rate: spec.clock_rate.get(), ..MpaEs::default() }) as Box<dyn FrameRtp>))
}

#[derive(Default)]
struct MpaEs {
    clock_rate: u32,
    clock: SampleClock,
    /// The first bytes of a frame that continues in the next packet.
    held: Vec<u8>,
    /// The timestamp of the packet that began the frame held, when it dates it.
    held_pts: Option<i64>,
    header: Option<Header>,
    announce: bool,
}

impl MpaEs {
    fn frame_out(&mut self, bytes: &[u8], header: Header, packet_ts: Option<i64>, out: &mut Vec<Depacketized>) {
        if self.header.is_none_or(|h| h.layer != header.layer || h.sample_rate != header.sample_rate) {
            self.announce = true;
        }
        self.header = Some(header);
        let pts = self.clock.stamp(packet_ts, header.samples(), header.sample_rate, self.clock_rate);
        out.push(Depacketized {
            pts,
            keyframe: true,
            data: Bytes::copy_from_slice(bytes),
            new_parameters: std::mem::take(&mut self.announce),
        });
    }
}

impl FrameRtp for MpaEs {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let Some(&[_, _, high, low]) = packet.payload.first_chunk::<4>() else {
            return Err("MPA payload shorter than its header".to_owned());
        };
        let data = packet.payload.get(4..).unwrap_or_default();
        let offset = usize::from(u16::from_be_bytes([high, low]));
        if packet.loss > 0 {
            self.clock.reset();
        }
        if offset == 0 {
            self.held.clear();
        } else if self.held.len() != offset || packet.loss > 0 {
            // The frame this continues is not what is held: drop both.
            self.held.clear();
            return Ok(());
        }
        let start_ts = if offset == 0 { Some(packet.elapsed) } else { self.held_pts };
        let mut buffer = std::mem::take(&mut self.held);
        buffer.extend_from_slice(data);
        let frames = mpa::split_frames(&buffer);
        let mut end = 0;
        for (n, frame) in frames.iter().enumerate() {
            let Some(bytes) = buffer.get(frame.offset..frame.offset + frame.len) else { break };
            self.frame_out(bytes, frame.header, if n == 0 { start_ts } else { None }, out);
            end = frame.offset + frame.len;
        }
        // What follows the last whole frame is the start of one that goes on.
        let rest = buffer.get(end..).unwrap_or_default();
        if let Some(header) = mpa::parse_header(rest)
            && rest.len() < header.frame_len()
            && rest.len() <= MAX_HELD
        {
            self.held = rest.to_vec();
            // A frame that begins after others in this packet is dated by the count.
            self.held_pts = if frames.is_empty() { start_ts } else { None };
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.header.and_then(|h| h.params().ok()).unwrap_or_default()
    }

    fn pending(&self) -> usize {
        self.held.len()
    }

    fn reset(&mut self) {
        self.held.clear();
        self.clock.reset();
    }
}
