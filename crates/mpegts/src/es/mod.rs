//! A track's frames as the elementary stream MPEG-TS carries: H.264 and
//! H.265 in Annex B (ITU-T H.264 and H.265, annex B) behind an access unit
//! delimiter, AAC behind ADTS headers (ISO/IEC 14496-3, 1.A.2), Opus behind
//! its control header (the Opus project's "Encapsulation of Opus in MPEG-2
//! Transport Stream", 6.1).
//!
//! One file per codec family (F30 CDC2): `h264`, `h265`, `aac`, `opus`, each
//! an [`Elementary`] and a [`Family`] line of [`FAMILIES`]. A lane that writes
//! a new stream type (MPEG-4 video, MPEG audio, AC-3, KLV...) adds a file and a
//! line here and edits no match.

mod aac;
mod annex_b;
mod g711;
mod h264;
mod h265;
mod opus;

use std::sync::Arc;

use oxrtc_core::{Carry, Codec, TrackInfo};

use crate::TsError;

/// How one family writes a track's frames, once built from the track.
pub(crate) trait Elementary: std::fmt::Debug + Send + Sync {
    /// The stream type of the program map table, and the stream's descriptors.
    fn stream_type(&self, channels: u16) -> (u8, Vec<u8>);

    /// Whether frames are pictures.
    fn video(&self) -> bool;

    /// Whether the PES packets use the private stream 1 id (Opus) instead of
    /// the next video or audio id.
    fn private_stream(&self) -> bool {
        false
    }

    /// The bytes of one frame.
    fn write(&self, data: &[u8], keyframe: bool) -> Result<Vec<u8>, TsError>;
}

/// What builds the elementary stream of one codec family.
pub(crate) struct Family {
    /// The codecs the family writes.
    pub(crate) codecs: &'static [Codec],
    /// The stream of a track of the family, or why not.
    pub(crate) build: fn(&TrackInfo) -> Result<Es, TsError>,
}

/// Every family: add a file, add its line.
const FAMILIES: &[Family] = &[h264::FAMILY, h265::FAMILY, aac::FAMILY, opus::FAMILY];

/// What MPEG-TS does not write, each with the sentence of the error (and the
/// lane that adds it).
const UNSUPPORTED: &[(Codec, &str)] = &[
    (
        Codec::Pcma,
        "G.711 in MPEG-TS: no stream type FFmpeg 8.0.1 reads (0x90, 0x91 and 0x06 measured); the streaming writer writes go2rtc's 0x90 and 0x91 when asked",
    ),
    (
        Codec::Pcmu,
        "G.711 in MPEG-TS: no stream type FFmpeg 8.0.1 reads (0x90, 0x91 and 0x06 measured); the streaming writer writes go2rtc's 0x90 and 0x91 when asked",
    ),
    (Codec::L16, "PCM in MPEG-TS"),
    (Codec::Jpeg, "Motion JPEG in MPEG-TS"),
    (Codec::Vp8, "VP8, VP9 and AV1 in MPEG-TS: not written yet"),
    (Codec::Vp9, "VP8, VP9 and AV1 in MPEG-TS: not written yet"),
    (Codec::Av1, "VP8, VP9 and AV1 in MPEG-TS: not written yet"),
    (Codec::Mpeg4Video, "MPEG-4 and MPEG-1/2 video in MPEG-TS: not written yet"),
    (Codec::Mpeg12Video, "MPEG-4 and MPEG-1/2 video in MPEG-TS: not written yet"),
    (Codec::MpegAudio, "MPEG audio and Dolby audio in MPEG-TS: not written yet"),
    (Codec::Ac3, "MPEG audio and Dolby audio in MPEG-TS: not written yet"),
    (Codec::Eac3, "MPEG audio and Dolby audio in MPEG-TS: not written yet"),
    (Codec::G722, "G.722, G.726, FLAC and PCM in MPEG-TS: no stream type"),
    (Codec::G726, "G.722, G.726, FLAC and PCM in MPEG-TS: no stream type"),
    (Codec::Flac, "G.722, G.726, FLAC and PCM in MPEG-TS: no stream type"),
    (Codec::L8, "G.722, G.726, FLAC and PCM in MPEG-TS: no stream type"),
    (Codec::L24, "G.722, G.726, FLAC and PCM in MPEG-TS: no stream type"),
    (Codec::Klv, "KLV in MPEG-TS: not written yet"),
    (Codec::PassVideo, "pass-through media is relayed over RTSP only"),
    (Codec::PassAudio, "pass-through media is relayed over RTSP only"),
    (Codec::PassData, "pass-through media is relayed over RTSP only"),
];

/// Whether MPEG-TS carries `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    let carried: Vec<Codec> = FAMILIES.iter().flat_map(|family| family.codecs.iter().copied()).collect();
    Carry::from_tables(codec, &carried, UNSUPPORTED)
}

/// How a track's frames are written.
#[derive(Debug, Clone)]
pub(crate) struct Es(Arc<dyn Elementary>);

impl Es {
    /// An elementary stream written by `writer`.
    pub(crate) fn new(writer: impl Elementary + 'static) -> Self {
        Self(Arc::new(writer))
    }

    /// The elementary stream of `track`, or why MPEG-TS does not carry it.
    pub(crate) fn of(track: &TrackInfo) -> Result<Self, TsError> {
        if track.codec.kind() != track.kind {
            return Err(TsError::Unsupported("a codec of the other kind"));
        }
        match FAMILIES.iter().find(|family| family.codecs.contains(&track.codec)) {
            Some(family) => (family.build)(track),
            None => {
                let why =
                    UNSUPPORTED.iter().find(|(codec, _)| *codec == track.codec).map_or("this codec", |(_, why)| why);
                Err(TsError::Unsupported(why))
            }
        }
    }

    /// [`Es::of`], and G.711 when `g711` is set: what the streaming writer carries.
    pub(crate) fn of_stream(track: &TrackInfo, g711: bool) -> Result<Self, TsError> {
        if g711 && g711::CODECS.contains(&track.codec) && track.kind == oxrtc_core::MediaKind::Audio {
            return g711::build(track);
        }
        Self::of(track)
    }

    /// The stream type of the program map table, and the stream's descriptors.
    pub(crate) fn stream_type(&self, channels: u16) -> (u8, Vec<u8>) {
        self.0.stream_type(channels)
    }

    /// Whether frames are pictures.
    pub(crate) fn video(&self) -> bool {
        self.0.video()
    }

    /// Whether the PES packets use the private stream 1 id.
    pub(crate) fn private_stream(&self) -> bool {
        self.0.private_stream()
    }

    /// The bytes of one frame.
    pub(crate) fn write(&self, data: &[u8], keyframe: bool) -> Result<Vec<u8>, TsError> {
        if data.len() > crate::MAX_FRAME_BYTES {
            return Err(TsError::TooLarge(data.len()));
        }
        self.0.write(data, keyframe)
    }
}

#[cfg(test)]
mod tests;
