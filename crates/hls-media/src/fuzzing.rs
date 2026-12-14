//! The harness of the `cmaf_init` fuzz target (`fuzz/`) and of its property
//! tests: any bytes as an init segment, and a valid init segment cut and
//! mutated by the input. Returns an error naming the invariant that broke; a
//! panic is a defect by itself.

use bytes::Bytes;
use oxrtc_core::{CodecParams, MediaKind};

use crate::build::{
    ASC_LC_48K_STEREO, H264_PPS, H264_SPS, H265_PPS, H265_SPS, H265_VPS, TrackSpec, aac_track, audio, avc_track, avcc,
    dfla, dops, esds, hvcc, init, sinf, trak, visual,
};
use crate::{Entry, Init, MAX_INIT_BYTES, MAX_PARAM_SET, MAX_TRACKS};

/// Valid init segments of every shape the parser reads: the seeds a mutation
/// starts from.
pub fn templates() -> Vec<Vec<u8>> {
    let spec = |id, handler: &'static [u8; 4], entry| TrackSpec {
        id,
        handler,
        timescale: 90_000,
        language: 0x55C4,
        entry,
        edit: Some((500, 2048)),
        wide: id % 2 == 0,
    };
    let hevc = visual(b"hvc1", 1920, 1080, &hvcc(4, &[(32, &[&H265_VPS]), (33, &[&H265_SPS]), (34, &[&H265_PPS])]));
    let opus = audio(b"Opus", 2, 48_000, &dops(2, 0));
    let flac = audio(b"fLaC", 2, 48_000, &dfla(48_000, 2));
    let encrypted = visual(
        b"encv",
        640,
        360,
        &[avcc(2, &[&H264_SPS], &[&H264_PPS]), sinf(b"avc1", b"cbcs", Some((1, 9)), Some(&[7u8; 16]))].concat(),
    );
    let wave = audio(b"mp4a", 2, 48_000, &crate::build::bx(b"wave", &esds(0x40, &ASC_LC_48K_STEREO)));
    vec![
        init(&[avc_track(1), aac_track(2)], 2, &[]),
        init(&[trak(&spec(1, b"vide", hevc)), trak(&spec(2, b"soun", opus))], 2, &[]),
        init(&[trak(&spec(1, b"vide", encrypted)), trak(&spec(2, b"soun", flac))], 2, &[]),
        init(&[trak(&spec(1, b"soun", wave))], 1, &[]),
    ]
}

fn invariants(data: &[u8]) -> Result<(), String> {
    let Ok(parsed) = Init::parse(data) else { return Ok(()) };
    if parsed.tracks.is_empty() || parsed.tracks.len() > MAX_TRACKS {
        return Err(format!("{} tracks", parsed.tracks.len()));
    }
    for track in &parsed.tracks {
        let sets: Vec<&Bytes> = match &track.entry {
            Entry::Avc { config, .. } => [&config.sps, &config.pps].into_iter().flatten().collect(),
            Entry::Hevc { config, .. } => [&config.vps, &config.sps, &config.pps].into_iter().flatten().collect(),
            _ => Vec::new(),
        };
        if sets.iter().any(|s| s.is_empty() || s.len() > MAX_PARAM_SET.min(data.len())) {
            return Err("a parameter set outside its bounds".into());
        }
        match track.track_info() {
            Err(why) => {
                if why.to_string().is_empty() {
                    return Err("an unsupported track without a reason".into());
                }
            }
            Ok(info) => {
                info.validate().map_err(|e| format!("a track the core refuses: {e}"))?;
                if info.clock_rate == 0 || info.channels == 0 {
                    return Err("a track with no clock or no channels".into());
                }
                if info.kind == MediaKind::Video && info.channels != 1 {
                    return Err("a picture with channels".into());
                }
                if let CodecParams::Aac { config } = &info.params
                    && config.is_empty()
                {
                    return Err("AAC with no config".into());
                }
            }
        }
    }
    Ok(())
}

/// Any bytes as an init segment, then a template cut and mutated by them.
pub fn init_bytes(data: &[u8]) -> Result<(), String> {
    if data.len() <= MAX_INIT_BYTES {
        invariants(data)?;
    }
    let (Some(&choice), Some(&cut), rest) = (data.first(), data.get(1), data.get(2..).unwrap_or_default()) else {
        return Ok(());
    };
    let all = templates();
    let mut bytes = all.get(usize::from(choice) % all.len()).cloned().unwrap_or_default();
    for pair in rest.as_chunks::<3>().0.iter() {
        let at =
            usize::from(u16::from_be_bytes([pair.first().copied().unwrap_or(0), pair.get(1).copied().unwrap_or(0)]));
        let len = bytes.len().max(1);
        if let Some(byte) = bytes.get_mut(at % len) {
            *byte ^= pair.get(2).copied().unwrap_or(0);
        }
    }
    let keep = bytes.len() * usize::from(cut) / 255;
    bytes.truncate(keep.max(1));
    invariants(&bytes)
}
