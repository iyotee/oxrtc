//! Init segments read: the ones oxrtc's own writer makes, the ones this
//! crate's builder makes with each field set as a test needs, and the limits.

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};
use oxrtc_mp4::{HevcEntry, Options, Writer};

use crate::build::*;
use crate::{Entry, Init, InitError, MAX_INIT_BYTES, MAX_TRACKS, Why};

fn track(id: u32, handler: &'static [u8; 4], entry: Vec<u8>) -> Vec<u8> {
    trak(&TrackSpec { id, handler, timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false })
}

#[test]
fn oxrtc_writer_init_gives_the_tracks_it_was_made_from() {
    let h264 = TrackInfo::video(Codec::H264)
        .with_params(CodecParams::H264 { sps: Bytes::from_static(&H264_SPS), pps: Bytes::from_static(&H264_PPS) });
    let h265 = TrackInfo::video(Codec::H265).with_params(CodecParams::H265 {
        vps: Bytes::from_static(&H265_VPS),
        sps: Bytes::from_static(&H265_SPS),
        pps: Bytes::from_static(&H265_PPS),
    });
    let aac = TrackInfo::audio(Codec::Aac, 48_000, 2)
        .with_params(CodecParams::Aac { config: Bytes::from_static(&ASC_LC_48K_STEREO) });
    let opus = TrackInfo::audio(Codec::Opus, 48_000, 2);
    for (tracks, hevc) in [
        (vec![h264.clone(), aac.clone()], HevcEntry::Hvc1),
        (vec![h265.clone(), opus.clone()], HevcEntry::Hvc1),
        (vec![h265.clone(), aac.clone()], HevcEntry::Hev1),
    ] {
        let writer = Writer::new(&tracks, Options { hevc, ..Options::default() }).unwrap();
        let init = Init::parse(writer.init_segment()).unwrap();
        assert_eq!(init.tracks.len(), tracks.len());
        for (read, wanted) in init.tracks.iter().zip(&tracks) {
            let info = read.track_info().unwrap();
            assert_eq!(&info, wanted, "{read:?}");
        }
        assert_eq!(init.trex.len(), tracks.len());
        assert!(init.tracks.iter().all(|t| t.protection.is_none()));
    }
}

#[test]
fn every_field_of_a_track_is_read() {
    let wide = trak(&TrackSpec {
        id: 7,
        handler: b"soun",
        timescale: 44_100,
        language: 0x1A41, // "fra"
        entry: audio(b"mp4a", 2, 44_100, &esds(0x40, &[0x12, 0x10])),
        edit: Some((600, 2112)),
        wide: true,
    });
    let init = Init::parse(&init(&[wide, avc_track(8)], 0, &[])).unwrap();
    assert_eq!(&init.major, b"iso6");
    assert!(init.compatible.contains(b"cmfc"));
    assert_eq!(init.timescale, 1000);
    let audio = init.tracks.first().unwrap();
    assert_eq!((audio.id, &audio.handler, audio.timescale), (7, b"soun", 44_100));
    assert_eq!(&audio.language, b"fra");
    assert_eq!(audio.edit.map(|e| (e.empty, e.media_time)), Some((600, 2112)));
    let info = audio.track_info().unwrap();
    assert_eq!((info.clock_rate, info.channels, info.kind), (44_100, 2, MediaKind::Audio));
    let video = init.tracks.get(1).unwrap();
    assert_eq!(&video.language, b"und");
    assert!(video.edit.is_none());
}

#[test]
fn nal_length_size_and_in_band_parameter_sets_are_reported() {
    let sets = |size, fourcc: &[u8; 4], sps: &[&[u8]], pps: &[&[u8]]| {
        let init = init(&[track(1, b"vide", visual(fourcc, 640, 360, &avcc(size, sps, pps)))], 1, &[]);
        Init::parse(&init).unwrap().tracks.remove(0)
    };
    for size in 1..=4 {
        let t = sets(size, b"avc1", &[&H264_SPS], &[&H264_PPS]);
        assert_eq!(t.entry.length_size(), Some(size));
        assert!(!t.entry.in_band());
    }
    let inband = sets(4, b"avc3", &[], &[]);
    assert!(inband.entry.in_band());
    assert_eq!(inband.track_info().unwrap().params, CodecParams::None);
    // avc3 with the sets in the box too: still in band, params known.
    let both = sets(4, b"avc3", &[&H264_SPS], &[&H264_PPS]);
    assert!(both.entry.in_band());
    assert!(matches!(both.track_info().unwrap().params, CodecParams::H264 { .. }));
}

#[test]
fn hevc_keeps_the_first_set_of_each_kind_and_hev1_is_in_band() {
    let extra: &[u8] = &[0x42, 0x01, 0x99];
    let config = hvcc(2, &[(34, &[&H265_PPS]), (32, &[&H265_VPS]), (33, &[&H265_SPS, extra])]);
    let t = track(1, b"vide", visual(b"hev1", 1920, 1080, &config));
    let t = Init::parse(&init(&[t], 1, &[])).unwrap().tracks.remove(0);
    let Entry::Hevc { config, width, height, .. } = &t.entry else { panic!("{:?}", t.entry) };
    assert_eq!((*width, *height, config.length_size), (1920, 1080, 2));
    assert_eq!(config.sps.as_deref(), Some(&H265_SPS[..]));
    assert!(t.entry.in_band());
    assert!(matches!(t.track_info().unwrap().params, CodecParams::H265 { .. }));
}

#[test]
fn codecs_oxrtc_does_not_carry_are_named_and_do_not_hide_the_others() {
    let esds_mp3 = audio(b"mp4a", 2, 44_100, &esds(0x6B, &[]));
    let zero = [0u8; 4];
    let entries = [
        (visual(b"av01", 640, 360, &bx(b"av1C", &zero)), "AV1"),
        (visual(b"vp09", 640, 360, &bx(b"vpcC", &zero)), "VP9"),
        (visual(b"mp4v", 640, 360, &[]), "MPEG-4 Part 2 video"),
        (audio(b"ac-3", 6, 48_000, &bx(b"dac3", &zero)), "AC-3"),
        (audio(b"ec-3", 6, 48_000, &bx(b"dec3", &zero)), "E-AC-3"),
        (audio(b".mp3", 2, 44_100, &[]), "MP3"),
        (esds_mp3, "MP3"),
    ];
    for (entry, name) in entries {
        let handler =
            if entry.get(4..8).is_some_and(|k| matches!(k, b"av01" | b"vp09" | b"mp4v")) { b"vide" } else { b"soun" };
        let init = Init::parse(&init(&[avc_track(1), track(2, handler, entry)], 2, &[])).unwrap();
        assert!(init.tracks.first().unwrap().track_info().is_ok());
        let err = init.tracks.get(1).unwrap().track_info().unwrap_err();
        assert_eq!(err.why, Why::Codec(name), "{err}");
        assert!(err.to_string().contains("not carried"), "{err}");
    }
    let unknown = Init::parse(&init(&[track(1, b"soun", audio(b"zzzz", 2, 44_100, &[]))], 1, &[])).unwrap();
    assert_eq!(unknown.tracks.first().unwrap().track_info().unwrap_err().why, Why::Unknown);
    let text = Init::parse(&init(&[avc_track(1), track(2, b"text", bx(b"tx3g", &[0; 8]))], 1, &[])).unwrap();
    assert!(text.tracks.get(1).unwrap().track_info().is_err());
}

#[test]
fn a_broken_configuration_makes_one_unsupported_track_not_an_error() {
    let broken = visual(b"avc1", 640, 360, &bx(b"avcC", &[2, 0, 0, 0]));
    let opus6 = audio(b"Opus", 6, 48_000, &dops(6, 1));
    let init =
        Init::parse(&init(&[avc_track(1), track(2, b"vide", broken), track(3, b"soun", opus6)], 3, &[])).unwrap();
    assert!(init.tracks.first().unwrap().track_info().is_ok());
    for t in &init.tracks[1..] {
        let err = t.track_info().unwrap_err();
        assert!(matches!(err.why, Why::Malformed(InitError::Bad(_))), "{err}");
    }
}

#[test]
fn encrypted_entries_report_their_scheme_and_keep_the_original_codec() {
    let cbcs = visual(
        b"encv",
        640,
        360,
        &[avcc(4, &[&H264_SPS], &[&H264_PPS]), sinf(b"avc1", b"cbcs", Some((1, 9)), Some(&[9u8; 16]))].concat(),
    );
    let cenc =
        audio(b"enca", 2, 48_000, &[esds(0x40, &ASC_LC_48K_STEREO), sinf(b"mp4a", b"cenc", None, None)].concat());
    let read = Init::parse(&init(&[track(1, b"vide", cbcs), track(2, b"soun", cenc)], 2, &[])).unwrap();
    let video = read.tracks.first().unwrap();
    let p = video.protection.as_ref().unwrap();
    assert_eq!((&p.original_format, &p.scheme), (b"avc1", b"cbcs"));
    let tenc = p.tenc.as_ref().unwrap();
    assert_eq!((tenc.crypt_blocks, tenc.skip_blocks, tenc.iv_size, tenc.protected), (1, 9, 0, true));
    assert_eq!(tenc.constant_iv.as_deref(), Some(&[9u8; 16][..]));
    assert_eq!(tenc.key_id, [0x42; 16]);
    assert_eq!(video.track_info().unwrap().codec, Codec::H264);
    let audio = read.tracks.get(1).unwrap();
    let p = audio.protection.as_ref().unwrap();
    assert_eq!((&p.scheme, p.tenc.as_ref().map(|t| t.iv_size)), (b"cenc", Some(8)));
    assert_eq!(audio.track_info().unwrap().codec, Codec::Aac);
    // An encrypted entry without its sinf is one unsupported track.
    let bare = visual(b"encv", 640, 360, &avcc(4, &[&H264_SPS], &[&H264_PPS]));
    let bare = Init::parse(&init(&[track(1, b"vide", bare)], 1, &[])).unwrap();
    assert!(bare.tracks.first().unwrap().track_info().is_err());
}

#[test]
fn the_edit_list_and_the_pssh_systems_are_reported() {
    let widevine = [0xed, 0xef, 0x8b, 0xa9, 0x79, 0xd6, 0x4a, 0xce, 0xa3, 0xc8, 0x27, 0xdc, 0xd5, 0x1d, 0x21, 0xed];
    let pssh = full(b"pssh", 0, &[&widevine[..], &0u32.to_be_bytes()[..]].concat());
    let init = Init::parse(&init(&[aac_track(1)], 1, &pssh)).unwrap();
    assert_eq!(init.pssh, vec![widevine]);
    let edit = init.tracks.first().unwrap().edit.unwrap();
    assert_eq!((edit.empty, edit.media_time), (0, 1024));
}

#[test]
fn sizes_of_64_bits_and_of_zero_are_read() {
    let mut raw = init(&[avc_track(1)], 1, &[]);
    // moov rewritten with a 64-bit size, followed by a box that runs to the end.
    let at = raw.windows(4).position(|w| w == b"moov").unwrap();
    let moov = raw.split_off(at - 4);
    let body = moov.get(8..).unwrap();
    raw.extend(bx64(b"moov", body));
    assert_eq!(Init::parse(&raw).unwrap().tracks.len(), 1);
    let mut to_end = init(&[avc_track(1)], 1, &[]);
    let at = to_end.windows(4).position(|w| w == b"moov").unwrap();
    to_end.splice(at - 4..at, 0u32.to_be_bytes());
    assert_eq!(Init::parse(&to_end).unwrap().tracks.len(), 1);
}

#[test]
fn flac_and_opus_are_read_from_their_boxes() {
    let flac = track(1, b"soun", audio(b"fLaC", 2, 44_100, &dfla(44_100, 2)));
    let opus = track(2, b"soun", audio(b"Opus", 1, 48_000, &dops(1, 0)));
    let init = Init::parse(&init(&[flac, opus], 2, &[])).unwrap();
    let f = init.tracks.first().unwrap().track_info().unwrap();
    assert_eq!((f.codec, f.clock_rate, f.channels), (Codec::Flac, 44_100, 2));
    assert!(matches!(f.params, CodecParams::Flac { .. }));
    let o = init.tracks.get(1).unwrap().track_info().unwrap();
    assert_eq!((o.codec, o.clock_rate, o.channels), (Codec::Opus, 48_000, 1));
}

#[test]
fn he_aac_with_no_declared_rate_takes_the_config_s() {
    // AAC-LC 44.1 kHz mono: 00010 0100 0001 000.
    let t = track(1, b"soun", audio(b"mp4a", 0, 0, &esds(0x40, &[0x12, 0x08])));
    let info = Init::parse(&init(&[t], 1, &[])).unwrap().tracks.remove(0).track_info().unwrap();
    assert_eq!((info.clock_rate, info.channels), (44_100, 1));
}

#[test]
fn he_aac_is_read_at_its_output_rate() {
    // SBR: object type 5, core rate 24 kHz (index 6), stereo, extension rate 48 kHz, core object type 2.
    let t = track(1, b"soun", audio(b"mp4a", 2, 48_000, &esds(0x40, &[0x2B, 0x11, 0x88])));
    let t = Init::parse(&init(&[t], 1, &[])).unwrap().tracks.remove(0);
    let info = t.track_info().unwrap();
    assert_eq!((info.codec, info.clock_rate, info.channels), (Codec::Aac, 48_000, 2));
    // The entry leaves the rate out: the config's core rate, which the engine corrects at the first frame.
    let t = track(1, b"soun", audio(b"mp4a", 2, 0, &esds(0x40, &[0x2B, 0x11, 0x88])));
    let info = Init::parse(&init(&[t], 1, &[])).unwrap().tracks.remove(0).track_info().unwrap();
    assert_eq!(info.clock_rate, 24_000);
}

#[test]
fn the_limits_are_held() {
    let big = vec![0u8; MAX_INIT_BYTES + 1];
    assert_eq!(Init::parse(&big), Err(InitError::TooLarge { len: MAX_INIT_BYTES + 1, max: MAX_INIT_BYTES }));
    let many: Vec<Vec<u8>> = (1..=u32::try_from(MAX_TRACKS).unwrap() + 1).map(avc_track).collect();
    assert_eq!(Init::parse(&init(&many, 0, &[])), Err(InitError::TooManyTracks));
    assert_eq!(Init::parse(&init(&many[..MAX_TRACKS], 0, &[])).unwrap().tracks.len(), MAX_TRACKS);
    // Nested wave boxes past MAX_DEPTH: one unsupported track.
    let mut nested = esds(0x40, &ASC_LC_48K_STEREO);
    for _ in 0..crate::MAX_DEPTH + 4 {
        nested = bx(b"wave", &nested);
    }
    let init =
        Init::parse(&init(&[avc_track(1), track(2, b"soun", audio(b"mp4a", 2, 48_000, &nested))], 2, &[])).unwrap();
    let err = init.tracks.get(1).unwrap().track_info().unwrap_err();
    assert_eq!(err.why, Why::Malformed(InitError::TooDeep));
}

#[test]
fn hostile_boxes_are_refused_without_echoing_their_bytes() {
    let valid = init(&[avc_track(1)], 1, &[]);
    assert_eq!(Init::parse(&[]), Err(InitError::NoMoov));
    assert_eq!(Init::parse(&valid[..valid.len() / 2]), Err(InitError::Short("init segment")));
    // A box smaller than its own header, and one that declares 4 GiB.
    assert!(matches!(Init::parse(&[0, 0, 0, 4, b'm', b'o', b'o', b'v']), Err(InitError::BoxSize(_))));
    assert!(matches!(Init::parse(&[0xFF, 0xFF, 0xFF, 0xFF, b'm', b'o', b'o', b'v', 0]), Err(InitError::Short(_))));
    assert!(matches!(
        Init::parse(&[0, 0, 0, 1, b'm', b'o', b'o', b'v', 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
        Err(InitError::Short(_) | InitError::BoxSize(_))
    ));
    assert_eq!(Init::parse(&init(&[], 0, &[])), Err(InitError::NoTracks));
    let text = InitError::Bad("avcC version is not 1").to_string();
    assert!(!text.contains('\u{0}'));
}

#[test]
fn a_cut_at_every_byte_never_panics_and_never_reads_past_the_end() {
    for template in crate::fuzzing::templates() {
        for cut in 0..template.len() {
            let _ = Init::parse(&template[..cut]);
        }
        assert!(Init::parse(&template).is_ok());
    }
}
