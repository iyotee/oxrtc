//! What the streaming writer ([`crate::StreamMux`]) is asked and what it
//! counts, and the datagram helper.

use bytes::Bytes;

use crate::{PACKET_SIZE, TsError};

/// Seven packets: what fits a UDP datagram under an Ethernet MTU, and what
/// every IPTV sender and SRT live sender cuts a stream at.
pub const DATAGRAM: usize = 7 * PACKET_SIZE;

/// How a [`crate::StreamMux`] writes. The defaults are FFmpeg's `mpegts`
/// muxer's (`pat_period` 0.1 s, `muxdelay` 0.7 s, tables before every
/// keyframe) with a clock reference every 40 ms at most (the standard's
/// limit is 100 ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuxOptions {
    /// How often the PAT and the PMT are written again, in milliseconds of
    /// stream time; 0 for never (they still come at the start, before every
    /// keyframe when [`MuxOptions::tables_at_keyframes`] says so, and after
    /// a discontinuity). 10 to 1000 otherwise.
    pub pat_period_ms: u32,
    /// The longest spacing of two clock references, in milliseconds: when
    /// the pictures are sparser than this, packets that carry the clock
    /// alone fill the gap. 10 to 100 (the standard's limit).
    pub pcr_period_ms: u32,
    /// How far every presentation and decode time is moved ahead of the
    /// clock reference, in milliseconds (0 to 10 000). A receiver buffers
    /// that much before it shows a picture.
    pub muxdelay_ms: u32,
    /// A constant rate, in bits per second (100 000 to 1 000 000 000):
    /// null packets fill what the frames leave, as an IPTV receiver wants.
    /// None for a variable rate.
    pub muxrate: Option<u32>,
    /// Whether the tables come before every keyframe of a picture track
    /// (FFmpeg's `pat_pmt_at_frames`), so that a reader that joins at one
    /// has them at once.
    pub tables_at_keyframes: bool,
    /// Whether G.711 (8 kHz mono) is carried, under go2rtc's stream types: `0x90`
    /// for A-law, `0x91` for mu-law. Off by default: FFmpeg 8.0.1 reads no
    /// stream type for it (measured: `0x90` and `0x91` give an unknown codec,
    /// `0x06` a data stream), so a player of `stream.ts` could not use it. For
    /// a receiver that reads those types (go2rtc's Tapo cameras, this crate's
    /// own [`crate::TsSource`]).
    pub g711: bool,
}

impl Default for MuxOptions {
    fn default() -> Self {
        Self {
            pat_period_ms: 100,
            pcr_period_ms: 40,
            muxdelay_ms: 700,
            muxrate: None,
            tables_at_keyframes: true,
            g711: false,
        }
    }
}

impl MuxOptions {
    /// Whether every option is inside its range.
    pub(crate) fn check(&self) -> Result<(), TsError> {
        if self.pat_period_ms != 0 && !(10..=1000).contains(&self.pat_period_ms) {
            return Err(TsError::Options("pat_period_ms is 0 or 10 to 1000"));
        }
        if !(10..=100).contains(&self.pcr_period_ms) {
            return Err(TsError::Options("pcr_period_ms is 10 to 100"));
        }
        if self.muxdelay_ms > 10_000 {
            return Err(TsError::Options("muxdelay_ms is 0 to 10000"));
        }
        if self.muxrate.is_some_and(|rate| !(100_000..=1_000_000_000).contains(&rate)) {
            return Err(TsError::Options("muxrate is 100000 to 1000000000 bits per second"));
        }
        Ok(())
    }
}

/// What a [`crate::StreamMux`] has written, for the metrics of whoever uses it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MuxCounters {
    /// Frames written.
    pub frames: u64,
    /// Frames refused (nothing written, nothing changed).
    pub refused: u64,
    /// Packets written, of every kind.
    pub packets: u64,
    /// PAT and PMT pairs written.
    pub tables: u64,
    /// Packets that carry a clock reference alone.
    pub clock_only: u64,
    /// Null packets of the constant rate.
    pub nulls: u64,
    /// Discontinuities written: asked for, or a time that jumped.
    pub discontinuities: u64,
}

/// The whole packets of a stream cut into pieces of `size` bytes at most (a
/// whole number of packets, 7 for a datagram: [`DATAGRAM`]); the pieces
/// share the bytes they come from.
#[derive(Debug, Clone)]
pub struct Chunks {
    rest: Bytes,
    size: usize,
}

/// [`Chunks`] of `bytes`, of `size` bytes rounded down to whole packets (at
/// least one).
pub fn chunks(bytes: &Bytes, size: usize) -> Chunks {
    Chunks { rest: bytes.clone(), size: (size / PACKET_SIZE).max(1) * PACKET_SIZE }
}

impl Iterator for Chunks {
    type Item = Bytes;

    fn next(&mut self) -> Option<Bytes> {
        if self.rest.is_empty() {
            return None;
        }
        let take = self.size.min(self.rest.len());
        Some(self.rest.split_to(take))
    }
}
