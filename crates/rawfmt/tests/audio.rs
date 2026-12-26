//! The ADTS, WAV and raw PCM readers on what FFmpeg 8 really writes: the AAC
//! frames are the ones ffprobe counts and serve back as the identical ADTS
//! stream, the samples of a WAV are the ones FFmpeg writes raw (G.711 and L16
//! exactly, decoded by FFmpeg again), and a pump on a TCP socket FFmpeg serves
//! plays a file at its own speed. Skipped when FFmpeg is absent (a failure where
//! OXRTC_NO_SKIP is set).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::{Factory, new_hub};
use oxrtc_core::aac::{Adts, AudioConfig};
use oxrtc_core::{Codec, CodecParams, Event, SourceError};
use oxrtc_rawfmt::{Format, Pump, PumpSpec, ReaderOptions, Registry, Unit};
use tools::{ffmpeg, ffprobe, run};

/// A tone that is never the same two samples in a row.
fn tone(rate: u32) -> String {
    format!("sine=frequency=440:sample_rate={rate}:duration=2,volume=0.5")
}

async fn make(dir: &Path, ffmpeg: &Path, name: &str, input: &str, args: &[&str]) -> Vec<u8> {
    let path = dir.join(format!("{}.bin", name.replace([' ', '(', ')', '/'], "_")));
    let target = path.to_str().unwrap().to_owned();
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", input];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", "2", "-y", &target]);
    let (ok, _, err) = run(ffmpeg, &all, Duration::from_secs(300)).await;
    assert!(ok, "ffmpeg could not make {name}: {err}");
    std::fs::read(&path).unwrap()
}

fn read_all(format: &Format, bytes: &[u8], step: usize) -> (Vec<oxrtc_core::TrackInfo>, Vec<(i64, Bytes)>) {
    let mut reader = Registry::builtin().build(format, &ReaderOptions::default()).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(step) {
        reader.push(piece, &mut out).unwrap();
    }
    reader.finish(&mut out);
    let (mut tracks, mut frames) = (Vec::new(), Vec::new());
    for unit in out {
        match unit {
            Unit::Tracks(t) => tracks.extend(t),
            Unit::Frame(f) => frames.push((f.pts, f.data)),
            _ => {}
        }
    }
    (tracks, frames)
}

async fn packets(ffprobe: &Path, file: &Path) -> usize {
    let args = ["-v", "error", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"];
    let mut all = args.to_vec();
    all.push(file.to_str().unwrap());
    let (ok, out, err) = run(ffprobe, &all, Duration::from_secs(60)).await;
    assert!(ok, "ffprobe: {err}");
    out.trim().parse().unwrap()
}

/// The ADTS stream a list of AAC frames makes again, headers written by the core.
fn adts_again(config: &Bytes, frames: &[(i64, Bytes)]) -> Vec<u8> {
    let header = Adts::of(&AudioConfig::parse(config).unwrap()).unwrap();
    frames.iter().flat_map(|(_, f)| [&header.header(f.len()).unwrap()[..], &f[..]].concat()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adts_frames_are_ffprobes_packets_and_serve_back_as_the_same_stream() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    for (name, rate, channels) in
        [("lc 44.1 stereo", 44_100u32, "2"), ("lc 16 mono", 16_000, "1"), ("lc 48 stereo", 48_000, "2")]
    {
        let bytes = make(dir.path(), &ffmpeg, name, &tone(rate), &["-c:a", "aac", "-ac", channels, "-f", "adts"]).await;
        let file = dir.path().join("probe.aac");
        std::fs::write(&file, &bytes).unwrap();
        let count = packets(&ffprobe, &file).await;
        for step in [1500, 7, 65_536] {
            let (tracks, frames) = read_all(&Format::Adts, &bytes, step);
            assert_eq!(tracks.len(), 1, "{name}");
            assert_eq!((tracks[0].codec, tracks[0].clock_rate), (Codec::Aac, rate), "{name}");
            assert_eq!(frames.len(), count, "{name} step {step}: ffprobe counts {count}");
            assert!(frames.iter().enumerate().all(|(i, f)| f.0 == 1024 * i as i64), "{name}: dated by samples");
            let CodecParams::Aac { config } = &tracks[0].params else { panic!() };
            assert_eq!(adts_again(config, &frames), bytes, "{name} step {step}: the identical ADTS stream");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adts_with_garbage_in_front_and_in_the_middle_loses_only_what_it_must() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let bytes = make(dir.path(), &ffmpeg, "lc", &tone(44_100), &["-c:a", "aac", "-f", "adts"]).await;
    let file = dir.path().join("probe.aac");
    std::fs::write(&file, &bytes).unwrap();
    let count = packets(&ffprobe, &file).await;
    let mut damaged = vec![0x47u8; 1024];
    damaged.extend_from_slice(&bytes[..bytes.len() / 2]);
    damaged.extend_from_slice(&[0x13; 300]);
    damaged.extend_from_slice(&bytes[bytes.len() / 2..]);
    let (_, frames) = read_all(&Format::Adts, &damaged, 999);
    // The stream is cut in the middle of a frame: that one and the one before
    // it (no header after it to confirm it) go with the garbage.
    assert!(frames.len() >= count - 3 && frames.len() < count, "{} of {count}", frames.len());
}

/// What FFmpeg writes of the same tone as raw samples.
async fn raw(dir: &Path, ffmpeg: &Path, rate: u32, channels: &str, codec: &str, format: &str) -> Vec<u8> {
    let args = ["-ar", &rate.to_string(), "-ac", channels, "-c:a", codec, "-f", format];
    make(dir, ffmpeg, &format!("raw {codec} {rate} {channels}"), &tone(rate), &args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wav_samples_are_the_ones_ffmpeg_writes_raw_for_every_rate_and_coding() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let cases: [(u32, &str, &str, &str, Codec); 8] = [
        (8000, "1", "pcm_s16le", "s16be", Codec::L16),
        (16_000, "1", "pcm_s16le", "s16be", Codec::L16),
        (48_000, "1", "pcm_s16le", "s16be", Codec::L16),
        (8000, "2", "pcm_s16le", "s16be", Codec::L16),
        (48_000, "2", "pcm_s16le", "s16be", Codec::L16),
        (8000, "1", "pcm_alaw", "alaw", Codec::Pcma),
        (8000, "1", "pcm_mulaw", "mulaw", Codec::Pcmu),
        (16_000, "2", "pcm_mulaw", "mulaw", Codec::Pcmu),
    ];
    for (rate, channels, codec, raw_format, expect) in cases {
        let wav = make(
            dir.path(),
            &ffmpeg,
            "wav",
            &tone(rate),
            &["-ar", &rate.to_string(), "-ac", channels, "-c:a", codec, "-f", "wav"],
        )
        .await;
        let expected = raw(
            dir.path(),
            &ffmpeg,
            rate,
            channels,
            if codec == "pcm_s16le" { "pcm_s16be" } else { codec },
            raw_format,
        )
        .await;
        let label = format!("{codec} {rate} Hz x{channels}");
        for step in [1, 4096] {
            if step == 1 && wav.len() > 200_000 {
                continue;
            }
            let (tracks, frames) = read_all(&Format::Wav, &wav, step);
            assert_eq!(
                (tracks[0].codec, tracks[0].clock_rate, tracks[0].channels.to_string()),
                (expect, rate, channels.to_owned()),
                "{label}"
            );
            let got: Vec<u8> = frames.iter().flat_map(|f| f.1.to_vec()).collect();
            assert_eq!(got, expected, "{label} step {step}: the samples FFmpeg writes raw");
            assert!(
                frames.windows(2).all(|w| w[1].0 - w[0].0 == i64::from(rate / 50)),
                "{label}: 20 ms by sample count"
            );
        }
        // The same samples as raw PCM by hint: the bytes of a raw file come back whole.
        let hint = match expect {
            Codec::L16 => format!("l16/{rate}/{channels}"),
            Codec::Pcma => format!("pcma/{rate}/{channels}"),
            _ => format!("pcmu/{rate}/{channels}"),
        };
        let (tracks, frames) = read_all(&Format::parse_hint(&hint).unwrap(), &expected, 1000);
        assert_eq!(tracks[0].clock_rate, rate, "{hint}");
        let got: Vec<u8> = frames.iter().flat_map(|f| f.1.to_vec()).collect();
        assert_eq!(got, expected, "{hint}");
    }
}

/// FFmpeg decoding `bytes` named as `input` format into signed 16-bit samples.
async fn decoded(ffmpeg: &Path, dir: &Path, bytes: &[u8], input: &[&str]) -> Vec<u8> {
    let file = dir.join("to_decode.bin");
    std::fs::write(&file, bytes).unwrap();
    let out = dir.join("decoded.s16");
    let mut args = vec!["-hide_banner", "-loglevel", "error"];
    args.extend_from_slice(input);
    args.extend_from_slice(&["-i", file.to_str().unwrap(), "-f", "s16le", "-y", out.to_str().unwrap()]);
    let (ok, _, err) = run(ffmpeg, &args, Duration::from_secs(120)).await;
    assert!(ok, "ffmpeg: {err}");
    std::fs::read(out).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ffmpeg_decodes_what_the_reader_gives_to_the_samples_of_the_source() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    for (codec, format, input) in [
        ("pcm_mulaw", "mulaw", ["-f", "mulaw", "-ar", "8000", "-ac", "1"]),
        ("pcm_alaw", "alaw", ["-f", "alaw", "-ar", "8000", "-ac", "1"]),
    ] {
        let wav =
            make(dir.path(), &ffmpeg, "src", &tone(8000), &["-ar", "8000", "-ac", "1", "-c:a", codec, "-f", "wav"])
                .await;
        let source = decoded(&ffmpeg, dir.path(), &wav, &[]).await;
        let (_, frames) = read_all(&Format::Wav, &wav, 3000);
        let again: Vec<u8> = frames.iter().flat_map(|f| f.1.to_vec()).collect();
        assert_eq!(decoded(&ffmpeg, dir.path(), &again, &input).await, source, "{format}");
    }
    let wav = make(
        dir.path(),
        &ffmpeg,
        "src16",
        &tone(16_000),
        &["-ar", "16000", "-ac", "2", "-c:a", "pcm_s16le", "-f", "wav"],
    )
    .await;
    let source = decoded(&ffmpeg, dir.path(), &wav, &[]).await;
    let (_, frames) = read_all(&Format::Wav, &wav, 3000);
    let again: Vec<u8> = frames.iter().flat_map(|f| f.1.to_vec()).collect();
    assert_eq!(decoded(&ffmpeg, dir.path(), &again, &["-f", "s16be", "-ar", "16000", "-ac", "2"]).await, source, "l16");
}

async fn free_port() -> u16 {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    socket.local_addr().unwrap().port()
}

/// A pump on a real TCP socket FFmpeg serves: (frames, the first one's delay, the end).
async fn pumped(
    ffmpeg: &Path,
    rate: u32,
    args: &[&str],
    format: Format,
) -> (Vec<(i64, usize)>, Duration, Result<(), SourceError>, u64) {
    let port = free_port().await;
    let url = format!("tcp://127.0.0.1:{port}?listen=1");
    let source = tone(rate);
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", &source];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", "2", "-y", &url]);
    let mut child = tokio::process::Command::new(ffmpeg)
        .args(&all)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let waiting = tokio::time::Instant::now();
    let socket = loop {
        match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            Ok(socket) => break socket,
            Err(_) if waiting.elapsed() < Duration::from_secs(60) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(error) => panic!("FFmpeg never listened on {port}: {error}"),
        }
    };
    let pump = Pump::new(Arc::new(Registry::builtin()));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { stall: Duration::from_secs(90), format: Some(format), ..PumpSpec::default() };
    let counters = pump.counters().clone();
    let outcome = factory.add("mic", pump, spec, Box::new(socket));
    let hub = new_hub(factory);
    let started = tokio::time::Instant::now();
    let mut sub = common::subscribe(&hub, "mic").await;
    let (mut got, mut first) = (Vec::new(), None);
    let result = loop {
        let ended = outcome.lock().unwrap().clone();
        if let Some(result) = ended {
            while let Ok(Ok(Event::Frame { frame, .. })) =
                tokio::time::timeout(Duration::from_millis(200), sub.recv()).await
            {
                got.push((frame.pts, frame.data.len()));
            }
            break result;
        }
        if let Ok(Ok(Event::Frame { frame, .. })) = tokio::time::timeout(Duration::from_millis(50), sub.recv()).await {
            first.get_or_insert(started.elapsed());
            got.push((frame.pts, frame.data.len()));
        }
    };
    let _ = child.wait().await;
    (got, first.unwrap_or_default(), result, counters.stats().frames)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_on_a_socket_ffmpeg_serves_plays_each_format_once_and_at_its_own_speed() {
    let Some(ffmpeg) = ffmpeg() else { return };
    // (rate, FFmpeg's arguments, the format, the frames the 2 seconds make at least).
    let cases: [(u32, &[&str], Format, usize); 4] = [
        (44_100, &["-c:a", "aac", "-ac", "2", "-f", "adts"], Format::Adts, 80),
        (16_000, &["-c:a", "pcm_s16le", "-f", "wav"], Format::Wav, 100),
        (8000, &["-c:a", "pcm_mulaw", "-ar", "8000", "-f", "mulaw"], Format::parse_hint("pcmu").unwrap(), 100),
        (8000, &["-c:a", "pcm_alaw", "-ar", "8000", "-f", "wav"], Format::Wav, 100),
    ];
    for (rate, args, format, least) in cases {
        let started = tokio::time::Instant::now();
        let (got, first, result, published) = pumped(&ffmpeg, rate, args, format).await;
        let took = started.elapsed();
        assert_eq!(result, Err(SourceError::Ended), "{format}");
        // Every frame of the file was published once. The pump releases the first
        // second at once (its lead) and a consumer that attaches after the tracks
        // are announced misses some of that burst, never a frame after it.
        assert!(published >= least as u64, "{format}: {published} frames published of {least}");
        assert!(got.len() >= least / 2, "{format}: {} frames of {least}", got.len());
        let step = got[1].0 - got[0].0;
        assert!(got.windows(2).all(|w| w[1].0 - w[0].0 == step), "{format}: no hole after the first frame");
        assert!(got.windows(2).all(|w| w[1].0 > w[0].0), "{format}: times go forward");
        assert!(took >= Duration::from_millis(900), "{format}: {took:?} for two seconds of sound");
        eprintln!("{format}: {} frames, first after {first:?}, whole in {took:?}", got.len());
    }
}
