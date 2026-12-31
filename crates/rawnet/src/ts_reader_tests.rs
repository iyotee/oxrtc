use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, MediaKind};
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

#[test]
fn the_decode_time_of_a_picture_is_handed_on() {
    let sps = [
        0x67, 0x64, 0x00, 0x1e, 0xac, 0xd9, 0x40, 0xa0, 0x2f, 0xf9, 0x70, 0x11, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00,
        0x00, 0x03, 0x00, 0x32, 0x0f, 0x16, 0x2d, 0x96,
    ];
    let track = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 {
        sps: Bytes::copy_from_slice(&sps),
        pps: Bytes::from_static(&[0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0]),
    });
    let mut mux = StreamMux::new(&[track], MuxOptions::default()).unwrap();
    let mut bytes = Vec::new();
    // I0 P3 B1 B2, shown two frames after their place in decode order.
    for (n, shown) in [0, 3, 1, 2].iter().enumerate() {
        let n = i64::try_from(n).unwrap();
        let nal: &[u8] = if n == 0 { &[0, 0, 0, 3, 0x65, 0x88, 0x80] } else { &[0, 0, 0, 3, 0x41, 0x9a, 0x02] };
        let frame = Frame::new(0, (shown + 2) * 3600, n == 0, Bytes::copy_from_slice(nal));
        bytes.extend_from_slice(&mux.push_decoded(0, &frame, n * 3600).unwrap());
    }
    let (mut reader, _) = reader();
    let mut units = Vec::new();
    reader.push(&bytes, &mut units).unwrap();
    reader.finish(&mut units);
    let got: Vec<(i64, i64)> = units
        .iter()
        .filter_map(|u| if let Unit::Frame(f) = u { Some((f.pts, f.decode_time())) } else { None })
        .collect();
    // From the earliest time of the stream (the first decode time).
    assert_eq!(got, vec![(7_200, 0), (18_000, 3_600), (10_800, 7_200), (14_400, 10_800)]);
}
