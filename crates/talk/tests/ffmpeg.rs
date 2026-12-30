//! The feeder against FFmpeg 8.0.1: the sound FFmpeg makes goes in, FFmpeg
//! decodes what comes out, and the level at 1 kHz is where it was.
//!
//! Skipped (and a failure where `OXRTC_NO_SKIP` is set) when FFmpeg is not
//! installed: `OXRTC_FFMPEG` names it, else `ffmpeg` of the `PATH`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use oxrtc_core::Codec;
use oxrtc_core::talk::{TalkFormat, TalkFrame};
use oxrtc_talk::{Feeder, Settings};
use tokio::time::Instant;

fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

fn ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("OXRTC_FFMPEG").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("ffmpeg"));
    Command::new(&path)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success()
        .then_some(path)
}

fn run(ffmpeg: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new(ffmpeg).args(["-v", "error", "-nostdin", "-y"]).args(args).output().unwrap();
    assert!(output.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

/// The amplitude at 1 kHz and the signal-to-noise ratio (dB) of mono `s16le`
/// samples at `rate`, over the middle of the sound (the first and last 150 ms
/// are left out).
fn tone(rate: u32, s16le: &[u8]) -> (f64, f64) {
    let samples: Vec<f64> = s16le.as_chunks::<2>().0.iter().map(|p| f64::from(i16::from_le_bytes(*p))).collect();
    let margin = rate as usize * 15 / 100;
    let body = &samples[margin..samples.len() - margin];
    let n = body.len() as f64;
    let (mut re, mut im, mut energy) = (0.0, 0.0, 0.0);
    for (i, x) in body.iter().enumerate() {
        let angle = std::f64::consts::TAU * 1000.0 * i as f64 / f64::from(rate);
        re += x * angle.cos();
        im += x * angle.sin();
        energy += x * x;
    }
    let amplitude = 2.0 * (re * re + im * im).sqrt() / n;
    let signal = amplitude * amplitude / 2.0;
    let noise = (energy / n - signal).max(1e-9);
    (amplitude, 10.0 * (signal / noise).log10())
}

/// A raw format: how FFmpeg writes it, reads it, and the speaker's format.
struct Raw {
    name: &'static str,
    muxer: &'static str,
    extra: &'static [&'static str],
    rate: u32,
    format: TalkFormat,
    /// Bytes of 20 ms.
    packet: usize,
}

fn raws() -> Vec<Raw> {
    vec![
        Raw {
            name: "alaw",
            muxer: "alaw",
            extra: &[],
            rate: 8000,
            format: TalkFormat::new(Codec::Pcma, 8000, 1),
            packet: 160,
        },
        Raw {
            name: "mulaw",
            muxer: "mulaw",
            extra: &[],
            rate: 8000,
            format: TalkFormat::new(Codec::Pcmu, 8000, 1),
            packet: 160,
        },
        Raw {
            name: "s16be",
            muxer: "s16be",
            extra: &[],
            rate: 16_000,
            format: TalkFormat::new(Codec::L16, 16_000, 1),
            packet: 640,
        },
        Raw {
            name: "g722",
            muxer: "g722",
            extra: &[],
            rate: 16_000,
            format: TalkFormat::new(Codec::G722, 8000, 1),
            packet: 160,
        },
        Raw {
            name: "g726le",
            muxer: "g726le",
            extra: &["-code_size", "4"],
            rate: 8000,
            format: TalkFormat::new(Codec::G726, 8000, 1),
            packet: 80,
        },
    ]
}

/// The packets of an Ogg stream (what FFmpeg's `ogg` muxer writes), without
/// the two header packets.
fn ogg_packets(data: &[u8]) -> Vec<Vec<u8>> {
    let (mut packets, mut current, mut at) = (Vec::new(), Vec::new(), 0);
    while data.get(at..at + 4) == Some(b"OggS") {
        let segments = usize::from(data[at + 26]);
        let table = &data[at + 27..at + 27 + segments];
        let mut body = at + 27 + segments;
        for &lace in table {
            current.extend_from_slice(&data[body..body + usize::from(lace)]);
            body += usize::from(lace);
            if lace < 255 {
                packets.push(std::mem::take(&mut current));
            }
        }
        at = body;
    }
    packets.into_iter().skip(2).collect()
}

fn feed(input: &TalkFormat, speaker: &TalkFormat, frames: Vec<TalkFrame>) -> Vec<u8> {
    let mut feeder = Feeder::new(input, speaker, &Settings::default()).unwrap();
    let start = Instant::now();
    let mut out = Vec::new();
    for (k, frame) in frames.iter().enumerate() {
        let now = start + Duration::from_millis(20) * k as u32;
        feeder.push(frame.clone(), now).unwrap();
        while let Some(frame) = feeder.pop(now).unwrap() {
            out.extend_from_slice(&frame.payload);
        }
    }
    let end = start + Duration::from_secs(60);
    feeder.poll(end).unwrap();
    while let Some(frame) = feeder.pop(end).unwrap() {
        out.extend_from_slice(&frame.payload);
    }
    out
}

#[test]
fn ffmpegs_sound_goes_through_and_ffmpeg_hears_the_same_tone() {
    let Some(ffmpeg) = ffmpeg() else { return skip("no FFmpeg (set OXRTC_FFMPEG)") };
    let dir = std::env::temp_dir().join(format!("oxrtc-talk-ffmpeg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let source = "sine=frequency=1000:sample_rate=48000:duration=3";

    // The inputs, as FFmpeg makes them: Opus in 20 ms packets, and each raw codec.
    let mut inputs: Vec<(String, TalkFormat, Vec<TalkFrame>)> = Vec::new();
    let opus_file = path("tone.opus");
    run(
        &ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            source,
            "-ac",
            "1",
            "-c:a",
            "libopus",
            "-application",
            "lowdelay",
            "-frame_duration",
            "20",
            "-b:a",
            "32k",
            "-f",
            "ogg",
            &opus_file,
        ],
    );
    let packets = ogg_packets(&std::fs::read(&opus_file).unwrap());
    assert!(packets.len() >= 148, "{} Opus packets", packets.len());
    let frames = packets.into_iter().enumerate().map(|(k, p)| TalkFrame::new(k as i64 * 960, p)).collect();
    inputs.push(("opus".into(), TalkFormat::new(Codec::Opus, 48_000, 2), frames));
    for raw in raws() {
        let file = path(&format!("tone.{}", raw.name));
        let mut args = vec!["-f", "lavfi", "-i", source, "-ac", "1", "-ar"];
        let rate = raw.rate.to_string();
        args.extend([rate.as_str(), "-f", raw.muxer, &file]);
        run(&ffmpeg, &args);
        let bytes = std::fs::read(&file).unwrap();
        let step = i64::from(raw.format.clock_rate) / 50;
        let frames = bytes
            .chunks_exact(raw.packet)
            .enumerate()
            .map(|(k, p)| TalkFrame::new(k as i64 * step, p.to_vec()))
            .collect();
        inputs.push((raw.name.into(), raw.format.clone(), frames));
    }

    // The reference: what FFmpeg itself hears of the tone at 16 kHz.
    let (reference, _) = tone(
        16_000,
        &run(
            &ffmpeg,
            &["-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=16000:duration=3", "-ac", "1", "-f", "s16le", "-"],
        ),
    );
    for (name, input, frames) in &inputs {
        for raw in raws() {
            let packets = feed(input, &raw.format, frames.clone());
            let file = path(&format!("out-{name}-{}", raw.name));
            std::fs::write(&file, &packets).unwrap();
            let mut args = vec!["-f", raw.muxer];
            let rate = raw.rate.to_string();
            args.extend(raw.extra.iter().copied());
            // The raw G.722 demuxer has one rate and no option to state it.
            if raw.muxer != "g722" {
                args.extend(["-ar", rate.as_str()]);
            }
            args.extend(["-ac", "1", "-i", &file, "-f", "s16le", "-"]);
            let (amplitude, snr) = tone(raw.rate, &run(&ffmpeg, &args));
            let db = 20.0 * (amplitude / reference).log10();
            assert!(db.abs() < 1.0, "{name} to {}: {db:.2} dB at 1 kHz", raw.name);
            assert!(snr > 18.0, "{name} to {}: signal to noise {snr:.1} dB", raw.name);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
