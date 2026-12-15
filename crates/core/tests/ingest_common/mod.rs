//! What the ingest tests share.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use crate::common::{DELTA, FakeFactory, KEY, Script, hub_with, limits};
use bytes::Bytes;
use oxrtc_core::{
    Codec, ConsumerTag, Event, Frame, Hub, Ingest, IngestConfig, PublishLease, PublishPolicy, PublishRequest,
    StaticAuthorizer, SubEnd, Subscription, TrackInfo,
};

pub const LAN: &str = "192.168.1.20:40000";

pub fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

pub fn request<'a>(protocol: &'static str, path: &'a str, peer: &str) -> PublishRequest<'a> {
    PublishRequest { protocol, path, peer: peer.parse().unwrap(), credentials: None }
}

/// `n` groups of 25 pictures, a keyframe each, 40 ms apart.
pub fn groups(n: usize) -> Vec<(u8, bool)> {
    (0..n).flat_map(|_| Script::gop(25)).collect()
}

pub fn open_hub() -> Arc<Hub> {
    hub_with(Arc::new(FakeFactory::default()), limits())
}

pub fn anyone() -> StaticAuthorizer {
    StaticAuthorizer::new().loopback_free(true)
}

pub fn ingest(hub: &Arc<Hub>, policy: PublishPolicy) -> Arc<Ingest> {
    Ingest::builder(hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", policy))
        .authorizer(Arc::new(anyone()))
        .build()
}

pub const LOOPBACK: &str = "127.0.0.1:40000";

pub fn lease(ingest: &Arc<Ingest>, path: &str) -> PublishLease {
    ingest.open(&request("rtsp", path, LOOPBACK)).unwrap()
}

/// The client's tracks and its first group of pictures.
pub fn publish_group(lease: &PublishLease, first_pts: i64) {
    lease.sink().set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    publish_more(lease, first_pts, 5);
}

pub fn publish_more(lease: &PublishLease, first_pts: i64, frames: i64) {
    for n in 0..frames {
        let key = n == 0;
        let data = Bytes::from_static(if key { KEY } else { DELTA });
        lease.sink().publish(Frame::new(0, first_pts + n * 3600, key, data)).unwrap();
    }
}

/// The next frame's `pts`, skipping track lists.
pub async fn next_pts(sub: &mut Subscription) -> i64 {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { frame, .. } => return frame.pts,
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
}

pub async fn ended(sub: &mut Subscription) -> SubEnd {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout") {
            Ok(_) => {}
            Err(end) => return end,
        }
    }
}
