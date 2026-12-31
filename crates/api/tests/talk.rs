//! Playing a sound on a camera's speaker (F12C2): `POST /api/ffmpeg`, `POST
//! /api/streams?dst=&src=`, `GET` and `DELETE /api/talk`, over in-memory
//! speakers and a scripted player. The real FFmpeg and a real camera are in
//! the binary's tests (`apps/oxrtc/tests/talk.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{
    ApiState, AudioPlayback, PlaybackError, PlaybackFrame, PlaybackPacing, PlaybackRequest, PlaybackStream,
};
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFactory, SpeakerFixture};
use oxrtc_core::{BoxFuture, CancellationToken, Codec, TalkFormat};

/// A player that yields `frames` frames of 20 ms (a ramp, so that the codec
/// is visible), one every 20 ms, and records what it was asked.
struct FakePlayer {
    frames: usize,
    refuse: Mutex<Option<PlaybackError>>,
    requests: Mutex<Vec<PlaybackRequest>>,
    live: Arc<AtomicUsize>,
}

impl FakePlayer {
    fn new(frames: usize) -> Arc<Self> {
        Arc::new(Self { frames, refuse: Mutex::new(None), requests: Mutex::new(Vec::new()), live: Arc::default() })
    }
    fn refusing(error: PlaybackError) -> Arc<Self> {
        let player = Self::new(1);
        *player.refuse.lock().unwrap() = Some(error);
        player
    }
    fn last(&self) -> PlaybackRequest {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).last().cloned().expect("a request")
    }
}

struct Sound {
    rate: u32,
    left: usize,
    sent: usize,
    live: Arc<AtomicUsize>,
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PlaybackStream for Sound {
    fn next(&mut self) -> BoxFuture<'_, Option<Result<PlaybackFrame, PlaybackError>>> {
        Box::pin(async move {
            if self.left == 0 {
                return None;
            }
            self.left -= 1;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let samples = (self.rate / 50) as usize;
            let pcm: Vec<u8> = (0..samples).flat_map(|i| ((i as i16) * 100).to_le_bytes()).collect();
            let offset = Duration::from_millis(20 * self.sent as u64);
            self.sent += 1;
            Some(Ok(PlaybackFrame { pcm: Bytes::from(pcm), offset }))
        })
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn dropped(&self) -> u64 {
        0
    }
}

impl AudioPlayback for FakePlayer {
    fn play(
        &self,
        request: PlaybackRequest,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Box<dyn PlaybackStream>, PlaybackError>> {
        let refused = self.refuse.lock().unwrap_or_else(PoisonError::into_inner).clone();
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).push(request.clone());
        let (frames, live) = (self.frames, self.live.clone());
        Box::pin(async move {
            if let Some(error) = refused {
                return Err(error);
            }
            live.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Sound { rate: request.rate, left: frames, sent: 0, live }) as Box<dyn PlaybackStream>)
        })
    }
}

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

/// An API over a hub of speaker-only streams, `cam` and `porch`.
fn api_with(speaker: Arc<FakeSpeaker>, player: Arc<FakePlayer>, rtsp: bool) -> Api {
    let factory = Arc::new(SpeakerFactory::default());
    factory.add("cam", speaker.clone());
    factory.add("porch", FakeSpeaker::new(vec![pcma()]));
    factory.add("mute", FakeSpeaker::without_speaker());
    let hub = SpeakerFactory::hub(factory, limits());
    for name in ["cam", "porch", "mute"] {
        hub.upsert(name, &[format!("speaker:{name}")]).unwrap();
    }
    let mut state = ApiState::new(hub.clone(), "1.2.3-test", auth()).with_playback(player);
    if rtsp {
        state = state.with_rtsp_listen("127.0.0.1:8554");
    }
    Api { router: oxrtc_api::router(state), hub, factory: Arc::default() }
}

fn api(speaker: &Arc<FakeSpeaker>, player: &Arc<FakePlayer>) -> Api {
    api_with(speaker.clone(), player.clone(), true)
}

async fn lines(api: &Api) -> Vec<serde_json::Value> {
    api.call(Method::GET, "/api/talk").await.json().as_array().unwrap().clone()
}

#[tokio::test]
async fn a_file_is_played_on_the_speaker_in_its_own_codec_and_the_line_goes_when_it_ends() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(10));
    let api = api(&speaker, &player);
    let reply = api.call(Method::POST, "/api/ffmpeg?dst=cam&file=beep.wav").await;
    assert_eq!((reply.status, reply.text().as_str()), (StatusCode::OK, ""), "go2rtc answers 200 with no body");
    let request = player.last();
    assert_eq!(
        (request.input.as_str(), request.rate, request.pacing, request.own),
        ("beep.wav", 8000, PlaybackPacing::Realtime, false)
    );
    let listed = lines(&api).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["stream"], "cam");
    assert_eq!(listed[0]["origin"], "file");
    assert_eq!(listed[0]["input"], "beep.wav");
    assert_eq!(
        (listed[0]["input_format"].as_str(), listed[0]["speaker_format"].as_str()),
        (Some("pcma/8000"), Some("pcma/8000"))
    );
    assert!(
        eventually(Duration::from_secs(5), || speaker.received().len() == 10).await,
        "{}",
        speaker.received().len()
    );
    let got = speaker.received();
    assert!(got.iter().all(|f| f.payload.len() == 160), "20 ms of A-law at 8 kHz is 160 bytes");
    assert_eq!(got[3].pts, 3 * 160, "the clock is the speaker's");
    assert_eq!(got[1].payload[1], oxrtc_audio::g711::encode_alaw(100), "the PCM is G.711 encoded");
    assert!(
        eventually(Duration::from_secs(5), || speaker.received().len() == 10
            && player.live.load(Ordering::SeqCst) == 0)
        .await
    );
    assert!(nothing_plays(&api).await, "the line is gone with the sound");
}

/// Waits until nothing is listed as playing.
async fn nothing_plays(api: &Api) -> bool {
    for _ in 0..100 {
        if lines(api).await.is_empty() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
async fn a_source_in_go2rtcs_spelling_plays_and_answers_the_streams_listing() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(1000));
    let api = api(&speaker, &player);
    let reply = api.call(Method::POST, "/api/streams?dst=cam&src=ffmpeg:beep.wav%23audio=pcma%23input=file").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.json().get("consumers").is_some(), "go2rtc answers the destination's JSON: {}", reply.text());
    let request = player.last();
    assert_eq!((request.input.as_str(), request.pacing), ("beep.wav", PlaybackPacing::Realtime));
    assert_eq!(lines(&api).await.len(), 1);
    // An empty src stops it (go2rtc's rule), and answers the same listing.
    let stopped = api.call(Method::POST, "/api/streams?dst=cam&src=").await;
    assert_eq!(stopped.status, StatusCode::OK, "{}", stopped.text());
    assert!(
        eventually(Duration::from_secs(3), || player.live.load(Ordering::SeqCst) == 0).await,
        "the player is dropped"
    );
    assert!(nothing_plays(&api).await);
    let seen = speaker.received().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(speaker.received().len(), seen, "nothing reaches the speaker after the stop");
}

#[tokio::test]
async fn delete_stops_a_sound_and_says_what_it_needs() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(1000));
    let api = api(&speaker, &player);
    assert_eq!(api.call(Method::POST, "/api/ffmpeg?dst=cam&live=rtsp://nas/x").await.status, StatusCode::OK);
    assert_eq!(player.last().pacing, PlaybackPacing::Live);
    assert_eq!(lines(&api).await.len(), 1);
    assert_eq!(api.call(Method::DELETE, "/api/talk").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(api.call(Method::DELETE, "/api/talk?dst=nowhere").await.status, StatusCode::NOT_FOUND);
    assert_eq!(api.call(Method::DELETE, "/api/talk?dst=cam").await.status, StatusCode::OK);
    assert!(eventually(Duration::from_secs(3), || player.live.load(Ordering::SeqCst) == 0).await);
    assert_eq!(api.call(Method::DELETE, "/api/talk?dst=cam").await.status, StatusCode::OK, "nothing plays: still 200");
    assert!(lines(&api).await.is_empty());
}

#[tokio::test]
async fn a_second_play_replaces_the_first_on_the_same_speaker() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(1000));
    let api = api(&speaker, &player);
    assert_eq!(api.call(Method::POST, "/api/ffmpeg?dst=cam&file=one.wav").await.status, StatusCode::OK);
    let first = lines(&api).await[0]["id"].as_u64().unwrap();
    assert_eq!(api.call(Method::POST, "/api/ffmpeg?dst=cam&file=two.wav").await.status, StatusCode::OK);
    assert!(
        eventually(Duration::from_secs(3), || player.live.load(Ordering::SeqCst) == 1).await,
        "the first player is dropped"
    );
    let now = lines(&api).await;
    assert_eq!(now.len(), 1);
    assert_ne!(now[0]["id"].as_u64().unwrap(), first);
    assert_eq!(now[0]["input"], "two.wav");
}

#[tokio::test]
async fn the_statuses_are_go2rtcs_with_oxrtcs_additions() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(3));
    let api = api(&speaker, &player);
    let status = |reply: Reply| reply.status;
    assert_eq!(status(api.call(Method::PUT, "/api/ffmpeg?dst=cam&file=a").await), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(status(api.call(Method::POST, "/api/ffmpeg?file=a").await), StatusCode::NOT_FOUND);
    assert_eq!(status(api.call(Method::POST, "/api/ffmpeg?dst=nowhere&file=a").await), StatusCode::NOT_FOUND);
    for query in [
        "dst=cam",
        "dst=cam&file=",
        "dst=cam&text=hi&voice=a%2Fb",
        "dst=cam&file=a&volume=9",
        "dst=cam&file=a&duration=0",
        "dst=cam&file=a%0Ab",
    ] {
        let reply = api.call(Method::POST, &format!("/api/ffmpeg?{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}: {}", reply.text());
    }
    // go2rtc refuses a quote, '&', '%' and '$'; the phrase reaches the engine as it is.
    let phrase = "/api/ffmpeg?dst=cam&text=it%27s%20100%25%20%24&voice=slt&lang=en";
    assert_eq!(status(api.call(Method::POST, phrase).await), StatusCode::OK);
    let request = player.last();
    let speech = request.speech.expect("a phrase");
    assert_eq!(
        (speech.text.as_str(), speech.voice.as_deref(), speech.lang.as_deref()),
        ("it's 100% $", Some("slt"), Some("en"))
    );
    assert_eq!(request.input, "");
    let listed = lines(&api).await;
    assert_eq!((listed[0]["origin"].as_str(), listed[0]["input"].as_str()), (Some("text"), Some("it's 100% $")));
    assert_eq!(status(api.call(Method::POST, "/api/streams?src=a").await), StatusCode::BAD_REQUEST);
    // go2rtc, measured: no `src` at all is the same as an empty one, it stops (`200`).
    assert_eq!(status(api.call(Method::POST, "/api/streams?dst=cam").await), StatusCode::OK);
    assert_eq!(
        status(api.call(Method::POST, "/api/streams?dst=cam&src=ffmpeg:a%23input=-f%20lavfi").await),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(api.call(Method::POST, "/api/streams?dst=cam&src=cam").await),
        StatusCode::BAD_REQUEST,
        "no stream plays into itself"
    );
    assert_eq!(status(api.call(Method::POST, "/api/streams?dst=nowhere&src=nowhere2").await), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_player_that_refuses_is_a_403_a_404_a_400_a_503_or_a_500_with_its_reason() {
    for (error, status) in [
        (PlaybackError::Forbidden("not in talk.media_dirs".into()), StatusCode::FORBIDDEN),
        (PlaybackError::NotFound("no such file".into()), StatusCode::NOT_FOUND),
        (PlaybackError::Invalid("concat: is not played".into()), StatusCode::BAD_REQUEST),
        (PlaybackError::Busy("the player is full".into()), StatusCode::SERVICE_UNAVAILABLE),
        (PlaybackError::Failed("ffmpeg is missing".into()), StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let speaker = FakeSpeaker::new(vec![pcma()]);
        let api = api(&speaker, &FakePlayer::refusing(error.clone()));
        let reply = api.call(Method::POST, "/api/ffmpeg?dst=cam&file=a.wav").await;
        assert_eq!(reply.status, status, "{error}");
        assert!(reply.text().contains(&error.to_string()), "{}", reply.text());
        assert_eq!(reply.headers.contains_key("retry-after"), status == StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(speaker.opens(), 0, "a refused input opens no session at the camera");
    }
}

#[tokio::test]
async fn a_camera_with_no_speaker_or_no_codec_in_common_is_a_500_that_says_which() {
    let player = FakePlayer::new(3);
    let api = api(&FakeSpeaker::new(vec![pcma()]), &player);
    let reply = api.call(Method::POST, "/api/ffmpeg?dst=mute&file=a.wav").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(reply.text().contains("mute: no speaker"), "{}", reply.text());
    let opus = TalkFormat::new(Codec::Opus, 48_000, 2);
    let api = api_with(FakeSpeaker::new(vec![opus]), player, true);
    let reply = api.call(Method::POST, "/api/ffmpeg?dst=cam&file=a.wav").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(reply.text().contains("codecs not matched") && reply.text().contains("opus/48000/2"), "{}", reply.text());
}

#[tokio::test]
async fn the_sound_of_another_stream_is_read_through_this_servers_own_rtsp_address() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(2));
    let api = api(&speaker, &player);
    let reply = api.call(Method::POST, "/api/streams?dst=cam&src=porch").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let request = player.last();
    assert_eq!(
        (request.input.as_str(), request.own, request.pacing),
        ("rtsp://127.0.0.1:8554/porch", true, PlaybackPacing::Live)
    );
    assert_eq!(lines(&api).await[0]["origin"], "stream");
    assert_eq!(lines(&api).await[0]["input"], "stream:porch");
    // With no RTSP server there is no address to read it by.
    let api = api_with(FakeSpeaker::new(vec![pcma()]), FakePlayer::new(2), false);
    let reply = api.call(Method::POST, "/api/streams?dst=cam&src=porch").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(reply.text().contains("RTSP server"), "{}", reply.text());
}

#[tokio::test]
async fn api_allow_talk_off_refuses_the_three_routes_that_act_and_the_listing_still_answers() {
    let (speaker, player) = (FakeSpeaker::new(vec![pcma()]), FakePlayer::new(3));
    let base = api(&speaker, &player);
    let hub = base.hub.clone();
    let state = ApiState::new(hub.clone(), "t", auth())
        .with_playback(player.clone())
        .with_permissions(Permissions { talk: false, ..Permissions::default() });
    let off = Api { router: oxrtc_api::router(state), hub, factory: Arc::default() };
    for (method, uri) in [
        (Method::POST, "/api/ffmpeg?dst=cam&file=a.wav"),
        (Method::POST, "/api/streams?dst=cam&src=a.wav"),
        (Method::DELETE, "/api/talk?dst=cam"),
    ] {
        let reply = off.call(method.clone(), uri).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert!(reply.text().contains("api.allow_talk"), "{}", reply.text());
    }
    assert_eq!(off.call(Method::GET, "/api/talk").await.status, StatusCode::OK);
    assert_eq!(speaker.opens(), 0);
}

#[tokio::test]
async fn the_push_half_of_post_streams_is_untouched_by_the_talk_half() {
    let api = api(&FakeSpeaker::new(vec![pcma()]), &FakePlayer::new(1));
    // `dst` is no stream: it is a URL to push to, and nothing is played.
    let reply = api.call(Method::POST, "/api/streams?src=cam&dst=rtmp://127.0.0.1:1/live/x").await;
    assert_ne!(reply.status, StatusCode::NOT_FOUND, "{}", reply.text());
    assert!(lines(&api).await.is_empty());
}
