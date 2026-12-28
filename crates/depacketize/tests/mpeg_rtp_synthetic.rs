//! The MPEG depacketizers (F30 MPG3) on packets this file cuts from the MPG1
//! elementary streams: the packetizations the captures do not have (a frame cut
//! across packets, several frames in one, the MPEG-2 extension header, a stream
//! configuration in band) and what a lost packet does.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;

use oxrtc_codec::{ac3, latm, mpa, mpeg4v, mpeg12v};
use oxrtc_core::{Codec, CodecParams};
use oxrtc_depacketize::{Depacketized, DepacketizerSpec, TrackDepacketizer};

fn es(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpeg/es").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// An RTP packet of payload type 96.
fn rtp(seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0x80, (u8::from(marker) << 7) | 96];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&[9, 9, 9, 9]);
    p.extend_from_slice(payload);
    p
}

fn spec(media: &str, encoding: &str, clock: u32, fmtp: Option<&str>) -> DepacketizerSpec {
    DepacketizerSpec {
        media: media.into(),
        encoding: encoding.into(),
        clock_rate: NonZeroU32::new(clock).unwrap(),
        channels: NonZeroU16::new(2),
        fmtp: fmtp.map(str::to_owned),
    }
}

/// What a cutting function answers: the packets (timestamp, marker, payload) and the frames they carry.
type Cut = (Vec<Packet>, Vec<Vec<u8>>);

/// A packet to send: timestamp, marker and payload.
type Packet = (u32, bool, Vec<u8>);

/// Packets (timestamp, marker, payload) in order, numbered from `first`, minus the numbers in `lose`.
fn feed(
    mut depacketizer: TrackDepacketizer,
    packets: &[(u32, bool, Vec<u8>)],
    lose: &[usize],
) -> (Vec<Depacketized>, TrackDepacketizer) {
    let mut out = Vec::new();
    for (n, (ts, marker, payload)) in packets.iter().enumerate() {
        if lose.contains(&n) {
            continue;
        }
        depacketizer.push(&rtp(n as u16, *ts, *marker, payload), &mut out).unwrap();
    }
    (out, depacketizer)
}

fn depacketizer(spec: DepacketizerSpec, codec: Codec) -> TrackDepacketizer {
    TrackDepacketizer::new(spec, codec, 8 << 20).unwrap()
}

// ---- MPEG audio --------------------------------------------------------------------

/// RFC 2250 section 3.5: frames in packets of at most `mtu` bytes, whole or cut, `per` whole frames to a packet.
fn mpa_packets(stream: &[u8], mtu: usize, per: usize) -> Cut {
    let frames: Vec<Vec<u8>> =
        mpa::split_frames(stream).iter().map(|f| stream[f.offset..f.offset + f.len].to_vec()).collect();
    let rate = mpa::parse_header(&frames[0]).unwrap().sample_rate;
    let mut packets = Vec::new();
    let mut samples = 0u64;
    let mut at = 0;
    while at < frames.len() {
        let ts = mpa::ticks(samples, 1, rate, 90_000) as u32;
        let len = frames[at].len();
        if len + 4 > mtu {
            for (n, chunk) in frames[at].chunks(mtu - 4).enumerate() {
                let offset = (n * (mtu - 4)) as u16;
                let last = (n + 1) * (mtu - 4) >= len;
                let mut p = vec![0, 0];
                p.extend_from_slice(&offset.to_be_bytes());
                p.extend_from_slice(chunk);
                packets.push((ts, last, p));
            }
            samples += 1152;
            at += 1;
        } else {
            let mut p = vec![0, 0, 0, 0];
            let mut taken = 0;
            while at + taken < frames.len() && taken < per && p.len() + frames[at + taken].len() <= mtu {
                p.extend_from_slice(&frames[at + taken]);
                taken += 1;
            }
            samples += 1152 * taken as u64;
            packets.push((ts, true, p));
            at += taken;
        }
    }
    (packets, frames)
}

#[test]
fn mpeg_audio_cut_across_packets_and_packed_several_to_a_packet_comes_out_whole() {
    let stream = es("mp2_44k_st.mp2"); // 417-byte frames
    for (mtu, per) in [(1400, 1), (1400, 3), (200, 1), (97, 1)] {
        let (packets, frames) = mpa_packets(&stream, mtu, per);
        let (out, _) = feed(depacketizer(spec("audio", "mpa", 90_000, None), Codec::MpegAudio), &packets, &[]);
        assert_eq!(out.len(), frames.len(), "mtu {mtu} per {per}");
        for (n, (got, want)) in out.iter().zip(&frames).enumerate() {
            assert!(got.data[..] == want[..], "mtu {mtu} per {per}: frame {n}");
            let exact = mpa::ticks(1152 * n as u64, 1, 44_100, 90_000) as i64;
            assert!((got.pts - exact).abs() <= 2, "mtu {mtu} per {per}: frame {n} pts {} want {exact}", got.pts);
        }
    }
}

#[test]
fn a_lost_piece_of_an_mpeg_audio_frame_costs_that_frame_only() {
    let stream = es("mp3_cbr_44k_st.mp3");
    let (packets, frames) = mpa_packets(&stream, 200, 1); // 3 pieces a frame
    let (out, _) = feed(depacketizer(spec("audio", "mpa", 90_000, None), Codec::MpegAudio), &packets, &[7]);
    assert_eq!(out.len(), frames.len() - 1);
    let lost = 7 / 3;
    for got in &out {
        assert!(frames.iter().any(|f| f[..] == got.data[..]));
    }
    assert!(!out.iter().any(|g| g.data[..] == frames[lost][..]));
    // The frames after it are dated by their own packets again.
    let after = out.iter().find(|g| g.data[..] == frames[lost + 1][..]).unwrap();
    let exact = mpa::ticks(1152 * (lost as u64 + 1), 1, 44_100, 90_000) as i64;
    assert!((after.pts - exact).abs() <= 2, "{} want {exact}", after.pts);
}

#[test]
fn a_continuation_that_continues_nothing_is_dropped() {
    let stream = es("mp2_44k_st.mp2");
    let (packets, _) = mpa_packets(&stream, 200, 1);
    // Start in the middle of the first frame.
    let (out, _) = feed(depacketizer(spec("audio", "mpa", 90_000, None), Codec::MpegAudio), &packets[1..], &[]);
    assert!(!out.is_empty());
    assert!(out.iter().all(|f| mpa::parse_header(&f.data).is_some_and(|h| h.frame_len() == f.data.len())));
}

// ---- AC-3 and E-AC-3 ---------------------------------------------------------------

/// RFC 4184 (`eac3` false) and RFC 4598: whole frames `per` to a packet, or a frame cut in pieces of `piece` bytes.
fn ac3_packets(stream: &[u8], eac3: bool, per: usize, piece: Option<usize>) -> Cut {
    let frames: Vec<Vec<u8>> =
        ac3::split(stream).iter().map(|f| stream[f.offset..f.offset + f.frame.len()].to_vec()).collect();
    let (mut packets, mut ts) = (Vec::new(), 0u32);
    let step = |f: &[u8]| match ac3::parse(f).unwrap() {
        ac3::Syncframe::Ac3(_) => 1536,
        ac3::Syncframe::Eac3(e) => e.samples(),
    };
    let mut at = 0;
    while at < frames.len() {
        match piece {
            Some(size) => {
                let count = frames[at].len().div_ceil(size);
                for (n, chunk) in frames[at].chunks(size).enumerate() {
                    let kind = match (eac3, n) {
                        (true, _) | (false, 0) => 1,
                        (false, _) => 3,
                    };
                    let header = [kind, count as u8];
                    packets.push((ts, n + 1 == count, [&header[..], chunk].concat()));
                }
                ts += step(&frames[at]);
                at += 1;
            }
            None => {
                let take = per.min(frames.len() - at);
                let mut p = vec![0, take as u8];
                for f in &frames[at..at + take] {
                    p.extend_from_slice(f);
                    ts += step(f);
                }
                packets.push((ts - (0..take).map(|k| step(&frames[at + k])).sum::<u32>(), true, p));
                at += take;
            }
        }
    }
    (packets, frames)
}

#[test]
fn ac3_frames_cut_or_packed_come_out_whole_and_one_every_1536_ticks() {
    for file in ["ac3_st.ac3", "ac3_51.ac3"] {
        let stream = es(file);
        for (per, piece) in [(1, None), (3, None), (1, Some(300)), (1, Some(1000))] {
            let (packets, frames) = ac3_packets(&stream, false, per, piece);
            let (out, d) = feed(depacketizer(spec("audio", "ac3", 48_000, None), Codec::Ac3), &packets, &[]);
            assert_eq!(out.len(), frames.len(), "{file} per {per} piece {piece:?}");
            for (n, (got, want)) in out.iter().zip(&frames).enumerate() {
                assert!(got.data[..] == want[..], "{file} frame {n}");
                assert_eq!(got.pts, 1536 * n as i64, "{file} frame {n}");
            }
            assert_eq!(d.params(), ac3::parse_ac3(&frames[0]).unwrap().params().unwrap());
        }
    }
}

#[test]
fn a_lost_piece_of_an_ac3_frame_costs_that_frame_only() {
    let (packets, frames) = ac3_packets(&es("ac3_st.ac3"), false, 1, Some(300));
    let pieces = frames[0].len().div_ceil(300);
    let (out, _) = feed(depacketizer(spec("audio", "ac3", 48_000, None), Codec::Ac3), &packets, &[pieces + 1]);
    assert_eq!(out.len(), frames.len() - 1);
    assert!(out.iter().all(|g| frames.iter().any(|f| f[..] == g.data[..])));
    // The frame after the hole is dated by its own packet.
    assert_eq!(out[1].pts, 2 * 1536);
}

#[test]
fn eac3_access_units_cut_or_packed_come_out_whole_with_dec3() {
    for file in ["eac3_st.eac3", "eac3_51.eac3"] {
        let stream = es(file);
        for (per, piece) in [(1, None), (2, None), (1, Some(400))] {
            let (packets, frames) = ac3_packets(&stream, true, per, piece);
            let (out, d) = feed(depacketizer(spec("audio", "eac3", 48_000, None), Codec::Eac3), &packets, &[]);
            // The last access unit is let go by the one after it.
            assert_eq!(out.len() + 1, frames.len(), "{file} per {per} piece {piece:?}");
            for (n, (got, want)) in out.iter().zip(&frames).enumerate() {
                assert!(got.data[..] == want[..], "{file} unit {n}");
                assert_eq!(got.pts, 1536 * n as i64, "{file} unit {n}");
            }
            assert!(matches!(d.params(), CodecParams::Eac3 { .. }), "{file}: {:?}", d.params());
        }
    }
}

// ---- MPEG-4 Visual -----------------------------------------------------------------

/// The VOP units of an MPEG-4 stream, after its configuration.
fn mpeg4_units(stream: &[u8]) -> (mpeg4v::Config, Vec<Vec<u8>>) {
    let config = mpeg4v::parse_config(stream).unwrap();
    let body = &stream[config.bytes.len()..];
    let mut starts = Vec::new();
    let mut previous = 0u8;
    for i in 0..body.len() - 3 {
        if body[i..i + 3] == [0, 0, 1] {
            let code = body[i + 3];
            if code == mpeg4v::GOV || (code == mpeg4v::VOP && previous != mpeg4v::GOV) {
                starts.push(i);
            }
            previous = code;
        }
    }
    let units = starts
        .iter()
        .enumerate()
        .map(|(n, &s)| body[s..starts.get(n + 1).copied().unwrap_or(body.len())].to_vec())
        .collect();
    (config, units)
}

fn cut(units: &[Vec<u8>], size: usize, header: &[u8]) -> Vec<(u32, bool, Vec<u8>)> {
    let mut packets = Vec::new();
    for (n, unit) in units.iter().enumerate() {
        let count = unit.len().div_ceil(size);
        for (k, chunk) in unit.chunks(size).enumerate() {
            packets.push((3600 * n as u32, k + 1 == count, [header, chunk].concat()));
        }
    }
    packets
}

fn key(unit: &[u8]) -> bool {
    unit.windows(5).find(|w| w[..4] == [0, 0, 1, mpeg4v::VOP]).is_some_and(|w| w[4] >> 6 == 0)
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn mpeg4_with_no_layer_in_band_gets_the_one_from_the_fmtp_before_every_intra_vop() {
    let stream = es("mpeg4_bf2.m4v");
    let (config, units) = mpeg4_units(&stream);
    let fmtp = format!("profile-level-id=1; config={}", hex_of(&config.bytes));
    let packets = cut(&units, 600, &[]);
    let (out, d) = feed(depacketizer(spec("video", "mp4v-es", 90_000, Some(&fmtp)), Codec::Mpeg4Video), &packets, &[]);
    assert_eq!(out.len(), units.len());
    for (n, (got, unit)) in out.iter().zip(&units).enumerate() {
        assert_eq!(got.keyframe, key(unit), "unit {n}");
        let want = if key(unit) { [&config.bytes[..], unit].concat() } else { unit.clone() };
        assert!(got.data[..] == want[..], "unit {n}");
        assert_eq!(got.pts, 3600 * n as i64);
        assert!(!got.new_parameters, "the layer came from the SDP, nothing changed");
    }
    assert_eq!(d.params(), config.params().unwrap());
}

#[test]
fn mpeg4_without_any_config_learns_it_from_the_stream_and_announces_it() {
    let stream = es("mpeg4_bf0.m4v");
    let (config, units) = mpeg4_units(&stream);
    // The first unit carries the configuration, as FFmpeg's encoders put it in the first packet.
    let mut with_config = units.clone();
    with_config[0] = [&config.bytes[..], &units[0]].concat();
    let packets = cut(&with_config, 500, &[]);
    let (out, d) = feed(depacketizer(spec("video", "mp4v-es", 90_000, None), Codec::Mpeg4Video), &packets, &[]);
    assert_eq!(out.len(), units.len());
    assert!(out[0].new_parameters && out[0].keyframe);
    assert!(out[1..].iter().all(|f| !f.new_parameters));
    assert_eq!(d.params(), config.params().unwrap());
    // An intra VOP without the layer gets the learned one.
    let later = out.iter().enumerate().skip(1).find(|(_, f)| f.keyframe).map(|(n, _)| n);
    if let Some(n) = later {
        assert!(out[n].data.starts_with(&config.bytes), "unit {n}");
    }
}

#[test]
fn mpeg4_does_not_start_on_an_intra_vop_while_no_layer_is_known() {
    // No config= in the SDP and none in band yet: an intra VOP out now would be a
    // random access point nobody can decode (no layer, no parameters). The stream
    // starts at the first intra VOP once the layer has been seen.
    let (config, units) = mpeg4_units(&es("mpeg4_bf0.m4v"));
    assert!(key(&units[0]));
    // An intra VOP and two others without the layer, then the layer with an intra VOP again.
    let mut sequence = units[..3].to_vec();
    let later = sequence.len();
    sequence.push([&config.bytes[..], &units[0]].concat());
    sequence.extend_from_slice(&units[1..3]);
    let packets = cut(&sequence, 500, &[]);
    let (out, d) = feed(depacketizer(spec("video", "mp4v-es", 90_000, None), Codec::Mpeg4Video), &packets, &[]);
    assert!(!out.is_empty());
    assert_eq!(out[0].pts, 3600 * later as i64, "nothing comes before the layer");
    assert!(out[0].keyframe && out[0].new_parameters);
    assert!(out[0].data.starts_with(&config.bytes));
    assert_eq!(d.params(), config.params().unwrap());
}

#[test]
fn mpeg4_waits_for_the_next_intra_vop_after_a_loss() {
    let stream = es("mpeg4_bf0.m4v");
    let (config, units) = mpeg4_units(&stream);
    let fmtp = format!("config={}", hex_of(&config.bytes));
    let packets = cut(&units, 400, &[]);
    // A packet in the middle of unit 3 (a P picture of the first group) is lost.
    let first_of_3 = packets.iter().position(|p| p.0 == 3 * 3600).unwrap();
    let (out, _) = feed(
        depacketizer(spec("video", "mp4v-es", 90_000, Some(&fmtp)), Codec::Mpeg4Video),
        &packets,
        &[first_of_3 + 1],
    );
    let next_key = (4..units.len()).find(|&n| key(&units[n])).unwrap_or(units.len());
    let kept: Vec<i64> = out.iter().map(|f| f.pts / 3600).collect();
    assert!(kept.iter().take_while(|&&n| n < 3).count() == 3, "{kept:?}");
    assert!(!kept.iter().any(|&n| (3..next_key as i64).contains(&n)), "{kept:?} next key {next_key}");
    assert!(next_key >= units.len() || kept.contains(&(next_key as i64)), "{kept:?}");
}

#[test]
fn mpeg4_frames_in_three_pieces_resist_the_garbage_a_camera_may_send() {
    let (config, units) = mpeg4_units(&es("mpeg4_bf2.m4v"));
    let fmtp = format!("config={}", hex_of(&config.bytes));
    let mut d = depacketizer(spec("video", "mp4v-es", 90_000, Some(&fmtp)), Codec::Mpeg4Video);
    let mut out = Vec::new();
    // Mid-picture packets from nowhere, then a stream.
    d.push(&rtp(0, 0, false, &[5, 5, 5]), &mut out).unwrap();
    d.push(&rtp(1, 0, true, &[]), &mut out).unwrap();
    assert!(out.is_empty());
    let packets = cut(&units, 1000, &[]);
    let (out, _) = feed(d, &packets, &[]);
    assert_eq!(out.len(), units.len());
}

// ---- MPEG-1 and MPEG-2 video -------------------------------------------------------

/// The pictures of an MPEG-1 or MPEG-2 stream, a sequence or GOP header with the picture behind it.
fn mpeg12_units(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut starts = Vec::new();
    let mut after_slice = true;
    for i in 0..bytes.len() - 3 {
        if bytes[i..i + 3] != [0, 0, 1] {
            continue;
        }
        match bytes[i + 3] {
            0xB3 | 0xB8 | 0x00 if after_slice => {
                starts.push(i);
                after_slice = false;
            }
            0x01..=0xAF => after_slice = true,
            _ => {}
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &s)| bytes[s..starts.get(n + 1).copied().unwrap_or(bytes.len())].to_vec())
        .collect()
}

fn picture_type(unit: &[u8]) -> u8 {
    mpeg12v::scan_pictures(unit).first().map_or(0, |p| match p.kind {
        mpeg12v::PictureType::I => 1,
        mpeg12v::PictureType::P => 2,
        mpeg12v::PictureType::B => 3,
        mpeg12v::PictureType::D => 4,
    })
}

#[test]
fn mpeg2_pictures_with_the_extension_header_come_out_as_they_were_cut() {
    for file in ["mpeg2_prog_bf2.m2v", "mpeg1_bf2.m1v", "mpeg2_422_bf2.m2v"] {
        let stream = es(file);
        let units = mpeg12_units(&stream);
        let sequence = mpeg12v::parse_sequence(&stream).unwrap();
        for extension in [false, true] {
            let mut packets = Vec::new();
            for (n, unit) in units.iter().enumerate() {
                let count = unit.len().div_ceil(800);
                for (k, chunk) in unit.chunks(800).enumerate() {
                    let mut header = vec![if extension { 0x04 } else { 0 }, 0, picture_type(unit), 0, 0, 0, 0, 0];
                    header.truncate(if extension { 8 } else { 4 });
                    packets.push((3600 * n as u32, k + 1 == count, [&header[..], chunk].concat()));
                }
            }
            let (out, d) = feed(depacketizer(spec("video", "mpv", 90_000, None), Codec::Mpeg12Video), &packets, &[]);
            assert_eq!(out.len(), units.len(), "{file} extension {extension}");
            for (n, (got, unit)) in out.iter().zip(&units).enumerate() {
                assert_eq!(got.keyframe, picture_type(unit) == 1, "{file} unit {n}");
                assert!(
                    got.data[..] == unit[..] || got.data[..] == [&sequence.bytes[..], &unit[..]].concat()[..],
                    "{file} unit {n}"
                );
                assert_eq!(got.pts, 3600 * n as i64);
            }
            assert_eq!(d.params(), sequence.params().unwrap(), "{file}");
        }
    }
}

#[test]
fn mpeg_video_waits_for_a_sequence_header_and_for_the_next_intra_picture_after_a_loss() {
    let stream = es("mpeg2_prog_bf2.m2v");
    let units = mpeg12_units(&stream);
    let mut packets = Vec::new();
    for (n, unit) in units.iter().enumerate() {
        let count = unit.len().div_ceil(500);
        for (k, chunk) in unit.chunks(500).enumerate() {
            packets.push((3600 * n as u32, k + 1 == count, [&[0, 0, picture_type(unit), 0][..], chunk].concat()));
        }
    }
    // Start at the second picture: nothing before an intra picture with a sequence header comes out.
    let first_key = units.iter().position(|u| picture_type(u) == 1).unwrap();
    let second = packets.iter().position(|p| p.0 == 3600).unwrap();
    let (out, _) = feed(depacketizer(spec("video", "mpv", 90_000, None), Codec::Mpeg12Video), &packets[second..], &[]);
    assert!(out.first().is_none_or(|f| f.keyframe));
    // A loss inside picture 4.
    let at = packets.iter().position(|p| p.0 == 4 * 3600).unwrap();
    let (out, _) = feed(depacketizer(spec("video", "mpv", 90_000, None), Codec::Mpeg12Video), &packets, &[at]);
    let next_key = (5..units.len()).find(|&n| picture_type(&units[n]) == 1).unwrap_or(units.len());
    let kept: Vec<i64> = out.iter().map(|f| f.pts / 3600).collect();
    assert!(first_key == 0 && kept.iter().take_while(|&&n| n < 4).count() == 4, "{kept:?}");
    assert!(!kept.iter().any(|&n| (4..next_key as i64).contains(&n)), "{kept:?} next key {next_key}");
}

// ---- AAC in LATM -------------------------------------------------------------------

/// A bit writer for the StreamMuxConfig a camera would put in band.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(&mut self, value: u32, width: usize) {
        for i in (0..width).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            *self.bytes.last_mut().unwrap() |= bit << (7 - self.used % 8);
            self.used += 1;
        }
    }
}

fn mux_config(asc: &[u8], sub_frames: u32, bits: &mut Bits) {
    bits.put(0, 1); // audioMuxVersion
    bits.put(1, 1); // allStreamsSameTimeFraming
    bits.put(sub_frames, 6);
    bits.put(0, 4); // numProgram
    bits.put(0, 3); // numLayer
    for &b in asc {
        bits.put(u32::from(b), 8);
    }
    bits.put(0, 3); // frameLengthType
    bits.put(0xFF, 8); // latmBufferFullness
    bits.put(0, 1); // otherDataPresent
    bits.put(0, 1); // crcCheckSumPresent
}

fn payload_length(len: usize, bits: &mut Bits) {
    for _ in 0..len / 255 {
        bits.put(255, 8);
    }
    bits.put((len % 255) as u32, 8);
}

#[test]
fn latm_in_band_config_and_several_frames_come_out_as_aac_with_the_asc() {
    let asc = latm::parse_stream_mux_config(&[0x40, 0x00, 0x23, 0x20, 0x3f, 0xc0]).unwrap().asc;
    assert_eq!(asc.len(), 2);
    let frames: Vec<Vec<u8>> = (0..6u8).map(|n| vec![n; 300 + usize::from(n) * 40]).collect();
    // Elements of two frames, the first with the configuration, the others with useSameStreamMux.
    let mut packets = Vec::new();
    for (n, pair) in frames.chunks(2).enumerate() {
        let mut bits = Bits::default();
        if n == 0 {
            bits.put(0, 1);
            mux_config(&asc, 1, &mut bits);
        } else {
            bits.put(1, 1);
        }
        for f in pair {
            payload_length(f.len(), &mut bits);
            for &b in f {
                bits.put(u32::from(b), 8);
            }
        }
        packets.push((2048 * n as u32, true, bits.bytes));
    }
    let d = depacketizer(spec("audio", "mp4a-latm", 48_000, Some("cpresent=1")), Codec::Aac);
    let (out, d) = feed(d, &packets, &[]);
    assert_eq!(out.len(), 6, "the second and third elements reuse the first's configuration");
    for (n, (got, want)) in out.iter().zip(&frames).enumerate() {
        assert!(got.data[..] == want[..], "frame {n}");
        assert_eq!(got.pts, 1024 * n as i64, "frame {n}");
    }
    assert_eq!(d.params(), CodecParams::Aac { config: asc.clone() });
    assert!(out[0].new_parameters);
}

#[test]
fn latm_with_cpresent_zero_and_no_config_is_refused() {
    let refused = TrackDepacketizer::new(spec("audio", "mp4a-latm", 48_000, Some("cpresent=0")), Codec::Aac, 1000);
    assert!(refused.is_err());
    let refused =
        TrackDepacketizer::new(spec("audio", "mp4a-latm", 48_000, Some("cpresent=0;config=zz")), Codec::Aac, 1000);
    assert!(refused.is_err());
}
