//! A hub with a camera that has a speaker, and the server in front of it
//! (F12D2): what the back channel tests share.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFactory};
use oxrtc_core::{Codec, Drivers, Hub, Limits, TalkFormat, Talker};
use oxrtc_rtsp_server::RtspServerConfig;

use super::{Clip, Factory, Running, config, start};

pub fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

/// A hub with stream `cam` (a clip and a speaker) and stream `mute` (a clip, no speaker).
pub fn world(speaker: &Arc<FakeSpeaker>, limits: Limits) -> Arc<Hub> {
    let clips = Arc::new(Factory::default());
    clips.clip("cam", Clip::synthetic());
    let speakers = Arc::new(SpeakerFactory::default());
    speakers.add("cam", speaker.clone() as Arc<dyn Talker>);
    let mut drivers = Drivers::new();
    drivers.register(clips);
    drivers.register(speakers);
    let hub = Hub::new(
        drivers,
        Limits {
            idle_grace: Duration::from_millis(300),
            probe_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(5),
            stall_timeout: Duration::from_secs(5),
            ..limits
        },
    );
    hub.upsert("cam", &["clip:cam", "speaker:cam"]).unwrap();
    hub.upsert("mute", &["clip:cam"]).unwrap();
    hub
}

pub async fn serve(speaker: &Arc<FakeSpeaker>) -> (Running, Arc<Hub>) {
    serve_with(speaker, config(), Limits::default()).await
}

pub async fn serve_with(speaker: &Arc<FakeSpeaker>, config: RtspServerConfig, limits: Limits) -> (Running, Arc<Hub>) {
    let hub = world(speaker, limits);
    (start(hub.clone(), config).await, hub)
}

pub fn rtp(seq: u16, timestamp: u32, marker: bool, pt: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80, pt | if marker { 0x80 } else { 0 }];
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&0x1234_5678u32.to_be_bytes());
    out.extend_from_slice(payload);
    out
}
