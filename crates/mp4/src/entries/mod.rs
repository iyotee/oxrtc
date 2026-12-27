//! The sample entry of each codec the MP4 writer carries (F30 CDC2): one file
//! per codec family, one line in [`ENTRIES`]. A lane that writes a new sample
//! entry (`vp08`, `av01`, `mp4v`, `ac-3`...) adds a file and a line here and
//! edits no match.
//!
//! [`entry`] is the one dispatch: the track of a codec, or the reason the
//! writer cannot carry it (a codec no file serves answers
//! [`Mp4Error::Unsupported`] with the sentence of [`UNSUPPORTED`]).

mod aac;
mod h264;
mod h265;
mod opus;
mod pcm;

use oxrtc_core::{Carry, Codec, MediaKind, TrackInfo};

use crate::boxes::audio_entry;
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error};

/// What builds the track of one codec family.
pub(crate) struct Entry {
    /// The codecs the family writes.
    pub(crate) codecs: &'static [Codec],
    /// The track of one of those codecs; `Err(MissingConfig)` while its
    /// configuration has not come.
    pub(crate) build: fn(&TrackInfo, u32, HevcEntry) -> Result<Track, Mp4Error>,
}

/// Every family: add a file, add its line.
const ENTRIES: &[Entry] = &[h264::ENTRY, h265::ENTRY, aac::ENTRY, opus::ENTRY, pcm::ENTRY];

/// What the writer refuses whatever the configuration, each with the
/// sentence of the error (and the lane that adds it).
const UNSUPPORTED: &[(Codec, &str)] = &[
    (Codec::Jpeg, "Motion JPEG"),
    (Codec::Vp8, "VP8, VP9 and AV1: no sample entry written yet"),
    (Codec::Vp9, "VP8, VP9 and AV1: no sample entry written yet"),
    (Codec::Av1, "VP8, VP9 and AV1: no sample entry written yet"),
    (Codec::Mpeg4Video, "MPEG-4 and MPEG-1/2 video: no sample entry written yet"),
    (Codec::Mpeg12Video, "MPEG-4 and MPEG-1/2 video: no sample entry written yet"),
    (Codec::MpegAudio, "MPEG audio, Dolby audio and FLAC: no sample entry written yet"),
    (Codec::Ac3, "MPEG audio, Dolby audio and FLAC: no sample entry written yet"),
    (Codec::Eac3, "MPEG audio, Dolby audio and FLAC: no sample entry written yet"),
    (Codec::Flac, "MPEG audio, Dolby audio and FLAC: no sample entry written yet"),
    (Codec::G722, "G.722, G.726, 8-bit and 24-bit PCM: no sample entry written yet"),
    (Codec::G726, "G.722, G.726, 8-bit and 24-bit PCM: no sample entry written yet"),
    (Codec::L8, "G.722, G.726, 8-bit and 24-bit PCM: no sample entry written yet"),
    (Codec::L24, "G.722, G.726, 8-bit and 24-bit PCM: no sample entry written yet"),
    (Codec::Klv, "KLV: no sample entry written yet"),
    (Codec::PassVideo, "pass-through media is relayed over RTSP only"),
    (Codec::PassAudio, "pass-through media is relayed over RTSP only"),
    (Codec::PassData, "pass-through media is relayed over RTSP only"),
];

/// The track of `info`, or why the writer cannot carry it.
pub(crate) fn entry(info: &TrackInfo, id: u32, hevc: HevcEntry) -> Result<Track, Mp4Error> {
    if info.codec.kind() != info.kind {
        return Err(Mp4Error::invalid("track", "a codec of the other kind"));
    }
    if info.clock_rate == 0 {
        return Err(Mp4Error::invalid("track", "a clock rate of 0"));
    }
    match ENTRIES.iter().find(|entry| entry.codecs.contains(&info.codec)) {
        Some(entry) => (entry.build)(info, id, hevc),
        None => {
            let why = UNSUPPORTED.iter().find(|(codec, _)| *codec == info.codec).map_or("this codec", |(_, why)| why);
            Err(Mp4Error::Unsupported(why))
        }
    }
}

/// Whether the writer carries `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    let carried: Vec<Codec> = ENTRIES.iter().flat_map(|entry| entry.codecs.iter().copied()).collect();
    Carry::from_tables(codec, &carried, UNSUPPORTED)
}

/// A picture side as a sample entry's 16 bits.
pub(super) fn dimension(value: u32) -> Result<u16, Mp4Error> {
    u16::try_from(value).map_err(|_| Mp4Error::invalid("picture size", "over 65535 pixels"))
}

/// An audio track of sample-entry type `kind` at `rate`, with `config` as its
/// codec box.
pub(super) fn audio_track(
    info: &TrackInfo,
    kind: &[u8; 4],
    rate: u32,
    config: Vec<u8>,
    codec: &str,
    packing: Packing,
) -> Result<Track, Mp4Error> {
    Ok(Track {
        kind: MediaKind::Audio,
        timescale: rate,
        width: 0,
        height: 0,
        entry: audio_entry(kind, info.channels, rate, &config)?,
        codec: codec.to_owned(),
        packing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_carried_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-mp4", carries);
        for (codec, _) in UNSUPPORTED {
            assert!(ENTRIES.iter().all(|entry| !entry.codecs.contains(codec)), "{codec:?} is in both tables");
        }
    }

    #[test]
    fn a_codec_has_one_entry_only() {
        for codec in Codec::ALL {
            assert!(ENTRIES.iter().filter(|entry| entry.codecs.contains(&codec)).count() <= 1, "{codec:?}");
        }
    }

    #[test]
    fn a_codec_no_file_serves_says_its_sentence() {
        let error = entry(&TrackInfo::video(Codec::Jpeg), 1, HevcEntry::Hvc1).unwrap_err();
        assert!(matches!(error, Mp4Error::Unsupported("Motion JPEG")), "{error:?}");
    }
}
