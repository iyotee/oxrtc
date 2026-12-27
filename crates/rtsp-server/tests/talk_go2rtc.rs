//! go2rtc 1.9.15 as the client of the back channel (F12D2): a go2rtc whose
//! only source is a stream of this server asks for the speaker as its client
//! does by default (`Require: www.onvif.org/ver20/backchannel`), and plays a
//! file on it with its own documented call, `POST /api/streams?dst=&src=
//! ffmpeg:<file>#audio=pcma#input=file`. The reference's own client speaks
//! through oxrtc and the speaker of the camera behind it hears it. Skipped,
//! loudly, where go2rtc (OXRTC_GO2RTC) or FFmpeg is absent (CI sets OXRTC_NO_SKIP).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::reference::{DEFAULT_GO2RTC, Reference, binary, free_port};
use common::speakers::{pcma, serve};
use common::tools::{ffmpeg, run};
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFixture, eventually};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// One HTTP request to go2rtc's API on loopback; its status and body.
async fn http(port: u16, method: &str, path: &str) -> (u16, String) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(30), socket.read_to_end(&mut answer)).await;
    let text = String::from_utf8_lossy(&answer).into_owned();
    let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|(_, body)| body.to_owned()).unwrap_or_default())
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_speaks_through_this_server_to_the_speaker() {
    let Some(go2rtc) = binary("OXRTC_GO2RTC", DEFAULT_GO2RTC) else { return };
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("tone.wav");
    let (ok, _, errors) = run(
        &ffmpeg,
        &[
            "-hide_banner",
            "-nostats",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:duration=3:sample_rate=8000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &wav.display().to_string(),
        ],
        Duration::from_secs(30),
    )
    .await;
    assert!(ok, "{errors}");

    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, hub) = serve(&speaker).await;
    let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| free_port());
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
         ffmpeg:\n  bin: \"{}\"\nstreams:\n  viaoxrtc: \"{}\"\n",
        ffmpeg.display().to_string().replace('\\', "/"),
        server.url("cam")
    );
    let _go2rtc =
        Reference::start(&go2rtc, |c| vec!["-config".into(), c.display().to_string()], "go2rtc.yaml", &text, rtsp)
            .await;
    // The probe link: go2rtc dials the camera, asking for its speaker.
    let (status, body) = http(api, "GET", "/api/streams?src=viaoxrtc&video=all&audio=all&microphone").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("sendonly"), "go2rtc found no speaker line in {body}");
    assert_eq!(speaker.sessions_started(), 0, "the camera was opened before anyone spoke");

    // Its documented call. Its API answers before every module has registered its schemes, so for the
    // first seconds the ffmpeg: one is "unsupported scheme": asked again, as a client would.
    let src = encoded(&format!("ffmpeg:{}#audio=pcma#input=file", wav.display().to_string().replace('\\', "/")));
    let (mut status, mut body) = (0, String::new());
    for _ in 0..40 {
        (status, body) = http(api, "POST", &format!("/api/streams?dst=viaoxrtc&src={src}")).await;
        if !body.contains("unsupported scheme") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(status, 200, "{body}");

    // Three seconds of A-law, in the packets go2rtc's FFmpeg cuts (128 ms: 1024 bytes, 23 of them: 2.944 s,
    // the same as the fixture camera measured for it, F12D1).
    assert!(
        eventually(Duration::from_secs(30), || speaker.received().len() >= 23).await,
        "only {} packets reached the speaker",
        speaker.received().len()
    );
    let got = speaker.received();
    assert_eq!(speaker.opened_formats(), vec![pcma()]);
    let bytes: usize = got.iter().map(|f| f.payload.len()).sum();
    assert!((22_000..=24_500).contains(&bytes), "{bytes} bytes of sound for a file of 3 s (24000 samples)");
    // A 1 kHz tone at 8 kHz is eight samples a cycle: the A-law bytes repeat with that period and are not one value.
    let distinct: std::collections::HashSet<u8> = got.iter().flat_map(|f| f.payload.iter().copied()).collect();
    assert!((4..=40).contains(&distinct.len()), "{} distinct values: not a tone", distinct.len());
    let first = &got[0].payload;
    assert_eq!(first[..8], first[8..16], "no period of eight samples in the first packet");
    // The talk is a consumer of the stream while it lasts; it is gone when go2rtc is done.
    let _ = hub;
    assert!(
        eventually(Duration::from_secs(20), || speaker.sessions_open() == 0).await,
        "the speaker's session stayed open after go2rtc finished"
    );
}
