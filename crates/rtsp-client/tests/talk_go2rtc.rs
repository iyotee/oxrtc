//! The talker against go2rtc 1.9.15 as an ONVIF backchannel camera (F12A3):
//! go2rtc's stream has a speaker producer, an `exec:` FFmpeg that writes what
//! it is sent to a WAV file (the reference's own documented configuration;
//! the exec ban is for this server, not for the reference), and its RTSP
//! server offers that speaker to a client that asks for the backchannel.
//! oxrtc opens its speaker line to it and sends ten seconds of a 1 kHz tone;
//! the file FFmpeg wrote is checked: its length, its tone, no gap.
//!
//! MediaMTX 1.21.3 cannot be a peer here: it has no server back channel (its
//! RTSP server offers none and its client skips them).
//!
//! Skipped when go2rtc or FFmpeg is absent (a failure where `OXRTC_NO_SKIP`
//! is set, as in CI); go2rtc is `OXRTC_GO2RTC`, else the one on `PATH`, and
//! FFmpeg `OXRTC_FFMPEG`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::speaker::{pcma, speaker_of};
use oxrtc_core::talk_testing::frames;
use oxrtc_core::{CancellationToken, TalkFrame, TalkLimits, TalkOpen};
use tokio::process::{Child, Command};

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
const SECONDS: usize = 10;

/// G.711 A-law of one 16-bit sample (ITU-T G.711, as the reference coder of
/// the standard's software tools does it: 13 bits, eight segments).
fn alaw(sample: i16) -> u8 {
    let mut pcm = i32::from(sample) >> 3;
    let mask = if pcm >= 0 {
        0xd5_u8
    } else {
        pcm = -pcm - 1;
        0x55
    };
    const ENDS: [i32; 8] = [0x1f, 0x3f, 0x7f, 0xff, 0x1ff, 0x3ff, 0x7ff, 0xfff];
    let Some(segment) = ENDS.iter().position(|end| pcm <= *end) else { return 0x7f ^ mask };
    let shifted = if segment < 2 { pcm >> 1 } else { pcm >> segment };
    let code = u8::try_from(((segment as i32) << 4) | (shifted & 0x0f)).unwrap();
    code ^ mask
}

/// The tone as 20 ms A-law frames at 8 kHz.
fn tone_frames(count: usize) -> Vec<TalkFrame> {
    frames(&pcma(), count)
        .into_iter()
        .enumerate()
        .map(|(n, frame)| {
            let payload: Vec<u8> = (0..160)
                .map(|i| {
                    let t = f64::from(u32::try_from(n * 160 + i).unwrap()) / 8000.0;
                    alaw((f64::sin(2.0 * std::f64::consts::PI * 1000.0 * t) * 12_000.0) as i16)
                })
                .collect();
            TalkFrame::new(frame.pts, payload)
        })
        .collect()
}

/// The signal's level at `hz`, relative to its total power (Goertzel).
fn level(samples: &[i16], hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / 8000.0;
    let (mut s1, mut s2) = (0.0_f64, 0.0_f64);
    for sample in samples {
        let s = f64::from(*sample) + 2.0 * w.cos() * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    let power = s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2;
    let total: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() * samples.len() as f64 / 2.0;
    if total == 0.0 { 0.0 } else { power / total }
}

/// The samples of a 16-bit mono WAV, whatever its (possibly unfinished) sizes.
fn samples_of(wav: &[u8]) -> Vec<i16> {
    let at = wav.windows(4).position(|w| w == b"data").expect("a data chunk");
    wav[at + 8..].as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect()
}

struct Go2rtc {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Go2rtc {
    async fn start(go2rtc: &Path, ffmpeg: &str) -> Self {
        let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| common::free_port());
        let dir = std::env::temp_dir().join(format!("oxrtc-talk-go2rtc-{}-{rtsp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\n  origin: \"*\"\n\
             rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
             webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n\
             srtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
             log:\n  level: debug\n\
             ffmpeg:\n  bin: \"{ffmpeg}\"\n\
             streams:\n  cam:\n\
             \x20   - \"ffmpeg:virtual?video=testsrc&size=720#video=h264\"\n\
             \x20   - \"exec:{ffmpeg} -hide_banner -loglevel error -f alaw -ar 8000 -i - -f wav -flush_packets 1 capture.wav#backchannel=1#audio=alaw/8000\"\n"
        );
        let path = dir.join("go2rtc.yaml");
        std::fs::write(&path, config).unwrap();
        let child = Command::new(go2rtc)
            .arg("-config")
            .arg(&path)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(dir.join("go2rtc.log")).unwrap())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // go2rtc listens on RTSP before its modules have registered the
        // schemes of its streams (a DESCRIBE in the gap is answered 404, on a
        // loaded machine for seconds); its WebRTC module is the last to say it
        // is up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !std::fs::read_to_string(dir.join("go2rtc.log")).unwrap_or_default().contains("[webrtc] listen udp") {
            assert!(tokio::time::Instant::now() < deadline, "go2rtc did not finish starting");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        Self { child, dir, port: rtsp }
    }

    /// Stops go2rtc. The FFmpeg it started may be killed before it ends its file
    /// (go2rtc on Linux does), hence `-flush_packets`: what it was sent is on
    /// the disk already, without it a killed FFmpeg leaves an empty file.
    /// The file, and go2rtc's log for a failure to show.
    async fn stop(mut self) -> (Vec<u8>, String) {
        let _ = self.child.kill().await;
        let capture = self.dir.join("capture.wav");
        let mut last = 0;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let size = std::fs::metadata(&capture).map_or(0, |m| m.len());
            if size > 44 && size == last {
                break;
            }
            last = size;
        }
        let wav = std::fs::read(&capture).unwrap_or_default();
        let log = std::fs::read_to_string(self.dir.join("go2rtc.log")).unwrap_or_default();
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        (wav, log)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_seconds_of_a_tone_reach_go2rtcs_speaker_producer_whole() {
    let go2rtc = std::env::var_os("OXRTC_GO2RTC").map_or_else(|| common::on_path("go2rtc"), PathBuf::from);
    let ffmpeg = std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| DEFAULT_FFMPEG.into());
    for bin in [go2rtc.as_path(), Path::new(&ffmpeg)] {
        if !bin.is_file() {
            common::skip(&format!("{} not found (set OXRTC_GO2RTC / OXRTC_FFMPEG)", bin.display()));
            return;
        }
    }
    let camera = Go2rtc::start(&go2rtc, &ffmpeg).await;
    let (_hub, talker) = speaker_of(&format!("rtsp://127.0.0.1:{}/cam?backchannel=1#talk_timeout=10", camera.port));
    let formats = talker.formats(CancellationToken::new()).await.unwrap_or_else(|e| {
        let log = std::fs::read_to_string(camera.dir.join("go2rtc.log")).unwrap_or_default();
        panic!(
            "the probe: {e}\n{}",
            log.lines().filter(|l| !l.contains("[webrtc] interface")).collect::<Vec<_>>().join("\n")
        )
    });
    assert!(formats.iter().any(|f| f.same_sound(&pcma())), "go2rtc's speaker takes A-law: {formats:?}");
    let open = TalkOpen::standalone(TalkLimits::default().queue, CancellationToken::new());
    let line = talker.open(pcma(), open).await.unwrap_or_else(|e| panic!("the line: {e}"));
    let started = tokio::time::Instant::now();
    for (n, frame) in tone_frames(SECONDS * 50).into_iter().enumerate() {
        tokio::time::sleep_until(started + Duration::from_millis(20 * u64::try_from(n).unwrap())).await;
        line.send(frame).unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(line);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (wav, log) = camera.stop().await;
    assert!(wav.len() > 44, "the speaker's FFmpeg wrote {} bytes; go2rtc said:\n{log}", wav.len());
    let samples = samples_of(&wav);
    let seconds = samples.len() as f64 / 8000.0;
    eprintln!("MEASURE go2rtc's capture of {SECONDS} s sent: {seconds:.3} s");
    assert!((seconds - SECONDS as f64).abs() <= SECONDS as f64 * 0.02, "{seconds} s of {SECONDS}");
    let body = &samples[800..samples.len() - 800];
    assert!(level(body, 1000.0) > 0.9, "the tone is there: {}", level(body, 1000.0));
    assert!(level(body, 1700.0) < 0.01, "and it is only the tone");
    // No gap: every 20 ms window of the tone has its energy.
    assert!(body.chunks(160).filter(|w| w.len() == 160).all(|w| w.iter().any(|s| s.abs() > 4000)), "a gap");
}
