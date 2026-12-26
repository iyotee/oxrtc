//! What the WHIP tests share: a camera as str0m makes one, the registry that lets it publish, the
//! server that answers it and a clip of real pictures to send.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic, dead_code)]

use std::sync::Arc;
use std::time::Duration;

use super::publisher::{PublisherClient, Unit, annex_b, connect_publisher};
use super::{ffmpeg_h264, synthetic_h264};
use oxrtc_core::{CancellationToken, CodecParams, Hub, Ingest, IngestConfig, PublishPolicy, StaticAuthorizer};
use oxrtc_webrtc::{PublishConfig, PublishOfferError, WebRtcConfig, WebRtcServer};
use str0m::RtcConfig;
use str0m::format::Codec as RtcCodec;
use str0m::media::MediaKind as RtcKind;

pub fn camera() -> RtcConfig {
    RtcConfig::new().clear_codecs().enable_vp8(true).enable_h264(true).enable_opus(true, false)
}

pub fn ingest_of(hub: &Arc<Hub>, override_publisher: bool) -> Arc<Ingest> {
    let config = IngestConfig { override_publisher, ..IngestConfig::default() }.with_policy("whip", PublishPolicy::Any);
    Ingest::builder(hub.clone())
        .config(config)
        .authorizer(Arc::new(StaticAuthorizer::new().loopback_free(true)))
        .build()
}

pub async fn whip_server(publish: PublishConfig, max_sessions: usize) -> WebRtcServer {
    let config = WebRtcConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        max_sessions,
        max_sessions_per_ip: max_sessions,
        publish,
        ..WebRtcConfig::default()
    };
    WebRtcServer::bind(config, CancellationToken::new()).await.unwrap()
}

/// A real clip's pictures (or the synthetic ones) as Annex B units a camera sends, 40 ms apart, and
/// Opus packets 20 ms apart, for `groups` runs of the clip.
pub async fn camera_units(groups: usize) -> Vec<Unit> {
    let (params, frames) = match ffmpeg_h264().await {
        Some(clip) => clip,
        None => synthetic_h264(),
    };
    let CodecParams::H264 { sps, pps } = &params else { panic!("H.264 parameters") };
    let mut units = Vec::new();
    let mut n = 0u64;
    for _ in 0..groups {
        for frame in &frames {
            let sets = frame.keyframe.then_some((sps.as_ref(), pps.as_ref()));
            units.push(Unit {
                line: 0,
                codec: RtcCodec::H264,
                data: annex_b(&frame.data, sets),
                time: 90_000 + n * 3600,
                at: Duration::from_millis(n * 40),
            });
            for half in 0..2u64 {
                units.push(Unit {
                    line: 1,
                    codec: RtcCodec::Opus,
                    data: vec![0xf8, 0xff, 0xfe],
                    time: 48_000 + (n * 2 + half) * 960,
                    at: Duration::from_millis(n * 40 + half * 20),
                });
            }
            n += 1;
        }
    }
    units
}

pub async fn publish(
    server: &WebRtcServer,
    ingest: &Arc<Ingest>,
    name: &str,
) -> Result<PublisherClient, PublishOfferError> {
    connect_publisher(server, ingest, name, camera(), &[RtcKind::Video, RtcKind::Audio]).await
}
