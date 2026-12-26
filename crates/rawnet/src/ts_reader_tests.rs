use bytes::Bytes;
use oxrtc_core::{Codec, MediaKind};
use oxrtc_mpegts::{MuxOptions, StreamMux};

use super::*;

/// A transport stream of `frames` Opus packets (20 ms each) made by the
/// crate's own writer.
pub(crate) fn opus_stream(frames: usize) -> Vec<u8> {
    let tracks = [TrackInfo::audio(Codec::Opus, 48_000, 2)];
    let mut mux = StreamMux::new(&tracks, MuxOptions { muxdelay_ms: 0, ..MuxOptions::default() }).unwrap();
    let mut out = mux.tables().to_vec();
    for n in 0..frames {
        let mut packet = vec![0xF8, 0xFF, 0xFE];
        packet.extend((0..40).map(|i| u8::try_from((n + i) % 251).unwrap()));
        let frame = Frame::new(0, i64::try_from(n).unwrap() * 960, true, Bytes::from(packet));
        out.extend_from_slice(&mux.push(0, &frame).unwrap());
    }
    out
}

fn reader() -> (TsReader, Arc<TsStats>) {
    let stats = Arc::new(TsStats::default());
    (TsReader::new("test".into(), None, 1000, 0, stats.clone()), stats)
}

fn frames(units: &[Unit]) -> Vec<(u8, i64, usize)> {
    units
        .iter()
        .filter_map(|u| match u {
            Unit::Frame(f) => Some((f.track, f.pts, f.data.len())),
            _ => None,
        })
        .collect()
}

#[test]
fn tracks_then_frames_with_the_streams_own_times() {
    let (mut reader, stats) = reader();
    let mut units = Vec::new();
    reader.push(&opus_stream(120), &mut units).unwrap();
    reader.finish(&mut units);
    let announced = units.iter().find_map(|u| if let Unit::Tracks(t) = u { Some(t.clone()) } else { None }).unwrap();
    assert_eq!((announced[0].kind, announced[0].codec), (MediaKind::Audio, Codec::Opus));
    let seen = frames(&units);
    assert_eq!(seen.len(), 120);
    assert!(seen.windows(2).all(|w| w[1].1 - w[0].1 == 960), "{:?}", &seen[..4]);
    assert_eq!(stats.get().source.frames, 120);
    assert!(stats.get().demux.packets > 10);
    assert_eq!(reader.dating(), Dating::Stream);
}

#[test]
fn the_same_frames_whatever_the_datagrams() {
    let bytes = opus_stream(200);
    let (mut whole, _) = reader();
    let mut a = Vec::new();
    whole.push(&bytes, &mut a).unwrap();
    whole.finish(&mut a);
    for size in [1_usize, 7, 188, 1316, 1317, 4000] {
        let (mut cut, _) = reader();
        let mut b = Vec::new();
        for piece in bytes.chunks(size) {
            cut.push(piece, &mut b).unwrap();
        }
        cut.finish(&mut b);
        assert_eq!(frames(&a), frames(&b), "datagrams of {size} bytes");
    }
}

#[test]
fn a_lost_datagram_is_one_continuity_break_and_the_stream_goes_on() {
    let bytes = opus_stream(200);
    let (mut reader, stats) = reader();
    let mut units = Vec::new();
    for (n, piece) in bytes.chunks(1316).enumerate() {
        if n == 4 {
            continue;
        }
        reader.push(piece, &mut units).unwrap();
    }
    reader.finish(&mut units);
    assert!(stats.get().demux.discontinuities >= 1);
    assert!(units.iter().any(|u| matches!(u, Unit::Note(Note::Dropped { .. }))));
    assert!(frames(&units).len() > 150, "{}", frames(&units).len());
}

#[test]
fn what_is_not_a_transport_stream_is_skipped_and_gives_nothing() {
    let (mut reader, stats) = reader();
    let mut units = Vec::new();
    reader.push(&[0x13; 5000], &mut units).unwrap();
    reader.finish(&mut units);
    assert!(frames(&units).is_empty());
    assert!(stats.get().demux.skipped_bytes > 0 || stats.get().demux.packets == 0);
}

#[test]
fn the_factory_builds_a_reader_that_writes_into_the_shared_stats() {
    let stats = Arc::new(TsStats::default());
    let factory = TsReader::factory("test".into(), None, 1000, stats.clone());
    let mut options = ReaderOptions::default();
    options.program = Some(1);
    let mut reader = factory(&oxrtc_rawfmt::Format::MpegTs { stride: 188 }, &options).unwrap();
    let mut units = Vec::new();
    reader.push(&opus_stream(30), &mut units).unwrap();
    assert!(stats.get().demux.packets > 0);
    assert!(reader.held() < 64 * 1024);
}
