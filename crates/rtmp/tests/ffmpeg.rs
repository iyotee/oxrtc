//! Real FFmpeg against this crate's state machines: publishing into them and
//! playing from them, with the digest handshake it sends, and timestamps past
//! 24 bits both ways.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::Path;
use std::time::Duration;

use common::media::{Packet, Tag, clip, framecrc, tags};
use common::peers::tools::{ffmpeg, run};
use common::{Wire, command, media_message};
use oxrtc_rtmp::message::{AUDIO, COMMAND_AMF0, VIDEO};
use oxrtc_rtmp::{Control, Form, ReaderStats, Scheme, UserControl};
use tokio::net::TcpListener;

/// What a publishing FFmpeg did.
struct Published {
    form: Form,
    media: Vec<Tag>,
    stats: ReaderStats,
    received: Vec<u8>,
}

/// Publishes `file` with `ffmpeg -c copy` into a server made of the crate.
async fn publish(ffmpeg: &Path, file: &Path, extra: &[&str]) -> Published {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live/cam", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (mut wire, handshake) = Wire::accept(socket).await;
        let (word, _) = wire.welcome().await;
        assert_eq!(word, "publish");
        let mut media = Vec::new();
        while let Some(message) = wire.next().await {
            if matches!(message.type_id, AUDIO | VIDEO) {
                let tag = Tag { type_id: message.type_id, timestamp: message.timestamp, data: message.payload };
                media.push(tag);
            } else if message.type_id == COMMAND_AMF0
                && command(&message.payload).is_some_and(|(name, ..)| name == "deleteStream")
            {
                break;
            }
        }
        Published { form: handshake.form(), media, stats: wire.reader.stats(), received: wire.received }
    });
    let mut args = vec!["-v", "error", "-i", file.to_str().unwrap(), "-c", "copy"];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["-f", "flv", &url]);
    let (ok, _, err) = run(ffmpeg, &args, Duration::from_secs(60)).await;
    assert!(ok, "ffmpeg could not publish: {err}");
    server.await.unwrap()
}

/// The audio and video tags of the clip, without the end-of-sequence tag the
/// FLV muxer adds when it closes a file.
fn media(file: &[u8]) -> Vec<Tag> {
    tags(file)
        .into_iter()
        .filter(|t| matches!(t.type_id, AUDIO | VIDEO) && !(t.type_id == VIDEO && t.data.get(1) == Some(&2)))
        .collect()
}

fn without_end(published: &[Tag]) -> Vec<Tag> {
    published.iter().filter(|t| !(t.type_id == VIDEO && t.data.get(1) == Some(&2))).cloned().collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_publishes_with_the_digest_handshake_and_every_tag_arrives() {
    let Some(ff) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let published = publish(&ff, &file, &[]).await;
    // FFmpeg signs its C1, so this server answered in the digest form. It
    // checks neither S1 nor S2 and sends S1 back as its C2 (D86).
    assert_eq!(published.form, Form::Digest(Scheme::DigestFirst));
    let sent = media(&std::fs::read(&file).unwrap());
    assert!(sent.len() > 100, "{}", sent.len());
    assert_eq!(without_end(&published.media), sent);
    let stats = published.stats;
    assert_eq!((stats.too_long, stats.over_budget, stats.dropped), (0, 0, 0));
    capture("ffmpeg-8-publish", &published.received);
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_publishes_timestamps_past_24_bits() {
    let Some(ff) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    // 20 000 s: 20 000 000 ms, over 0xFFFFFF.
    let published = publish(&ff, &file, &["-output_ts_offset", "20000"]).await;
    let sent = media(&std::fs::read(&file).unwrap());
    let got = without_end(&published.media);
    assert_eq!(got.len(), sent.len());
    for (got, sent) in got.iter().zip(&sent).skip(2) {
        assert_eq!(got.data, sent.data);
        assert_eq!(got.timestamp, sent.timestamp + 20_000_000);
    }
}

/// Serves `media` to one FFmpeg that plays, `offset` added to every time, and
/// returns what FFmpeg's `framecrc` saw.
async fn play(ffmpeg: &Path, media: Vec<Tag>, offset: u32) -> Vec<Packet> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live/cam", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (mut wire, _) = Wire::accept(socket).await;
        let (word, _) = wire.welcome().await;
        assert_eq!(word, "play");
        for tag in media {
            assert!(wire.send(&media_message(tag.type_id, tag.timestamp + offset, tag.data)).await);
            wire.drain();
        }
        capture("ffmpeg-8-play", &wire.received);
        wire.send(&Control::UserControl(UserControl::StreamEof(1)).message()).await;
        wire.status("NetStream.Play.Stop").await;
        while wire.next().await.is_some() {}
    });
    let packets = framecrc(ffmpeg, &url).await;
    server.await.unwrap();
    packets
}

/// The writer's compressed headers (a message of the same message stream states
/// only what changed) read by FFmpeg: the same packets, times, sizes and
/// checksums as FFmpeg reads from the file itself.
#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_plays_what_the_writer_writes() {
    let Some(ff) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let all = tags(&std::fs::read(&file).unwrap());
    let expected = framecrc(&ff, file.to_str().unwrap()).await;
    assert!(expected.len() > 100);
    assert_eq!(play(&ff, all.clone(), 0).await, expected);
    // Past 24 bits: the same packets 20 000 s later.
    let late = play(&ff, all, 20_000_000).await;
    assert_eq!(late.len(), expected.len());
    for (late, early) in late.iter().zip(&expected) {
        assert_eq!(late.what, early.what);
        assert!((late.dts - early.dts - 20_000_000).abs() <= 1, "{late:?} {early:?}");
        assert!((late.pts - early.pts - 20_000_000).abs() <= 1, "{late:?} {early:?}");
    }
}

/// With `OXRTC_RTMP_CAPTURE=<dir>`, writes what a real client sent, for the
/// fixtures.
fn capture(name: &str, bytes: &[u8]) {
    if let Some(dir) = std::env::var_os("OXRTC_RTMP_CAPTURE") {
        std::fs::write(Path::new(&dir).join(name), bytes).unwrap();
    }
}
