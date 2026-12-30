//! `GET /api/v1/streams` and `/{name}`, `POST /{name}/restart` and `/kick`
//! (F21C1 WHAT (5) and (7)). The native shape, independent of go2rtc's
//! (`GET /api/streams`, [`crate::streams`]): whether a stream can be read and
//! whether its source delivers (the same `available` and `online`), its
//! sources and their tracks, its consumers counted by kind.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use oxrtc_core::info::{SourceState, StreamSnapshot};
use serde::Serialize;

use super::authz::{self, Action};
use super::page::Page;
use crate::ApiState;
use crate::routes::Query;

#[derive(Debug, Serialize)]
struct StreamItem {
    name: String,
    /// The two words `GET /api/streams` answers, from the hub's one
    /// definition of them (D215): `available`, the stream has tracks to
    /// read, a slate's included; `online`, a source delivers its own media.
    /// A camera nobody reads, or one that cannot be reached, is neither (its
    /// `sources[].state` says which).
    available: bool,
    online: bool,
    sources: Vec<SourceItem>,
    tracks: Vec<super::tracks::TrackItem>,
    /// Consumers counted by kind (`webrtc`, `rtsp`, `preload`...), MediaMTX
    /// has no such count, go2rtc's `GET /api/streams` lists each instead.
    consumers: std::collections::BTreeMap<String, usize>,
    /// The source delivering now: its kind (its URL's scheme: `rtsp`,
    /// `publisher`, `ffmpeg`...) and its place in `sources`; MediaMTX's
    /// `source` (`type`, `id`). None while no source runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<RunningSource>,
    /// Bytes the sources delivered (MediaMTX's `inboundBytes`) and the
    /// consumers were written (`outboundBytes`), since the stream was made.
    inbound_bytes: u64,
    outbound_bytes: u64,
    /// Frames the sources refused as malformed or oversized
    /// (`inboundFramesInError`).
    inbound_frames_in_error: u64,
}

#[derive(Debug, Serialize)]
struct RunningSource {
    #[serde(rename = "type")]
    kind: String,
    index: usize,
}

#[derive(Debug, Serialize)]
struct SourceItem {
    url: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    frames: u64,
    bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_frame_age_ms: Option<u64>,
}

fn item(snapshot: StreamSnapshot) -> StreamItem {
    let (available, online) = (snapshot.available(), snapshot.online());
    let sources = snapshot
        .sources
        .iter()
        .map(|s| SourceItem {
            url: s.url.clone(),
            state: s.state.as_str(),
            error: s.last_error.clone(),
            frames: s.frames,
            bytes: s.bytes,
            last_frame_age_ms: s.last_frame_age.map(|a| u64::try_from(a.as_millis()).unwrap_or(u64::MAX)),
        })
        .collect();
    let tracks = snapshot.sources.iter().flat_map(|s| s.tracks.iter()).map(super::tracks::item).collect();
    let mut consumers = std::collections::BTreeMap::new();
    for consumer in &snapshot.consumers {
        *consumers.entry(consumer.kind.clone()).or_insert(0usize) += 1;
    }
    let source = snapshot
        .sources
        .iter()
        .position(|s| matches!(s.state, SourceState::Running | SourceState::Publishing))
        .and_then(|index| {
            let url = &snapshot.sources.get(index)?.url;
            Some(RunningSource {
                kind: url.split_once(':').map_or(url.as_str(), |(scheme, _)| scheme).to_owned(),
                index,
            })
        });
    StreamItem {
        name: snapshot.name.clone(),
        available,
        online,
        sources,
        tracks,
        consumers,
        source,
        inbound_bytes: snapshot.sources.iter().map(|s| s.bytes).sum(),
        outbound_bytes: snapshot.consumers.iter().map(|c| c.bytes).sum(),
        inbound_frames_in_error: snapshot.sources.iter().map(|s| s.rejected).sum(),
    }
}

/// `GET /api/v1/streams?page=&per_page=`.
pub(crate) async fn list(State(state): State<ApiState>, uri: axum::http::Uri) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Read)?;
    let query = Query::of(&uri).map_err(|e| super::fail(StatusCode::BAD_REQUEST, e.message()))?;
    let page = Page::of(&query)?;
    let mut names: Vec<_> = state.hub.streams();
    names.sort_by(|a, b| a.name().cmp(b.name()));
    let (slice, listing) = page.slice(&names);
    let items: Vec<StreamItem> = slice.iter().map(|s| item(s.snapshot())).collect();
    #[derive(Serialize)]
    struct Listed {
        page_count: usize,
        item_count: usize,
        items: Vec<StreamItem>,
    }
    Ok(super::ok(&Listed { page_count: listing.page_count, item_count: listing.item_count, items }))
}

/// `GET /api/v1/streams/{name}`.
pub(crate) async fn get(State(state): State<ApiState>, Path(name): Path<String>) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Read)?;
    let stream = state.hub.get(&name).ok_or_else(|| super::fail(StatusCode::NOT_FOUND, "unknown stream"))?;
    Ok(super::ok(&item(stream.snapshot())))
}

/// `POST /api/v1/streams/{name}/restart`: stops its running sources so the
/// hub starts each again at its next demand ([`oxrtc_core::Hub::restart`]) -
/// useful after a camera's reboot; neither reference has it. Gated on
/// `api.allow_kick` like `kick`: both interrupt what a viewer is watching
/// (readers keep their place across a restart, but the picture pauses until
/// the new run's next keyframe).
pub(crate) async fn restart(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    request: Request,
) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Kick)?;
    authz::pace(&state, crate::mp4::remote(request.extensions()).map(|a| a.ip()))?;
    match state.hub.restart(&name) {
        Some(restarted) => {
            tracing::info!(stream = %name, restarted, "api: v1 stream restart");
            Ok(super::ok_status())
        }
        None => Err(super::fail(StatusCode::NOT_FOUND, "unknown stream")),
    }
}

/// `POST /api/v1/streams/{name}/kick?kind=`: every consumer, or one kind,
/// MediaMTX's `kind` names. Answers `501` until `oxrtc_core::Stream::kick`
/// (F21O1) lands: a fresh `Hub::restart` would displace sources, not
/// consumers.
pub(crate) async fn kick(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    request: Request,
) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Kick)?;
    authz::pace(&state, crate::mp4::remote(request.extensions()).map(|a| a.ip()))?;
    let uri = request.uri();
    let query = Query::of(uri).map_err(|e| super::fail(StatusCode::BAD_REQUEST, e.message()))?;
    if state.hub.get(&name).is_none() {
        return Err(super::fail(StatusCode::NOT_FOUND, "unknown stream"));
    }
    let _kind = query.first("kind");
    Err(super::fail(StatusCode::NOT_IMPLEMENTED, "kicking a stream's consumers waits for F21O1's Stream::kick"))
}

#[cfg(test)]
mod tests {
    use oxrtc_core::info::{ConsumerSnapshot, SourceSnapshot};
    use oxrtc_core::queue::ConsumerClass;
    use oxrtc_core::{Codec, TrackInfo};

    use super::*;

    fn source(state: SourceState, tracks: Vec<TrackInfo>) -> SourceSnapshot {
        SourceSnapshot {
            url: "fake:cam".into(),
            state,
            tracks,
            track_frames: vec![],
            frames: 0,
            bytes: 0,
            rejected: 0,
            demand: 0,
            failures: 0,
            last_error: None,
            last_frame_age: None,
            reads: None,
            talk: None,
            detail: None,
            publisher: None,
            gap: None,
        }
    }

    fn consumer(kind: &str) -> ConsumerSnapshot {
        ConsumerSnapshot {
            id: 1,
            kind: kind.into(),
            remote: None,
            user_agent: None,
            class: ConsumerClass::Live,
            frames: 0,
            bytes: 0,
            dropped: 0,
            talk: None,
            protocol: None,
            url: None,
        }
    }

    /// A camera that cannot be reached was answered `"state": "online"`, and
    /// one retrying `"available"`: neither is readable and neither delivers.
    #[test]
    fn a_camera_that_cannot_be_reached_is_neither_available_nor_online() {
        let words = |state: SourceState| {
            let tracks =
                if matches!(state, SourceState::Running) { vec![TrackInfo::video(Codec::H264)] } else { vec![] };
            let snapshot = StreamSnapshot { name: "a".into(), sources: vec![source(state, tracks)], consumers: vec![] };
            let json = serde_json::to_value(item(snapshot)).unwrap();
            (json["available"].as_bool(), json["online"].as_bool())
        };
        assert_eq!(words(SourceState::Running), (Some(true), Some(true)));
        for down in [
            SourceState::Idle,
            SourceState::Retrying { attempt: 2, error: "no route".into() },
            SourceState::Failed { error: "no route".into() },
        ] {
            assert_eq!(words(down.clone()), (Some(false), Some(false)), "{down:?}");
        }
    }

    #[test]
    fn consumers_are_counted_by_kind() {
        let snapshot = StreamSnapshot {
            name: "a".into(),
            sources: vec![],
            consumers: vec![consumer("webrtc"), consumer("webrtc"), consumer("rtsp")],
        };
        let item = item(snapshot);
        assert_eq!(item.consumers.get("webrtc"), Some(&2));
        assert_eq!(item.consumers.get("rtsp"), Some(&1));
    }

    #[test]
    fn bytes_frames_in_error_and_the_running_source_are_summed_as_mediamtx_does() {
        let mut idle = source(SourceState::Idle, vec![]);
        idle.url = "fake:spare".into();
        idle.bytes = 5;
        let mut running = source(SourceState::Running, vec![TrackInfo::video(Codec::H264)]);
        running.url = "rtsp://***@cam/stream".into();
        running.bytes = 1_000;
        running.rejected = 3;
        let mut a = consumer("rtsp");
        a.bytes = 400;
        let mut b = consumer("webrtc");
        b.bytes = 50;
        let snapshot = StreamSnapshot { name: "a".into(), sources: vec![idle, running], consumers: vec![a, b] };
        let json = serde_json::to_value(item(snapshot)).unwrap();
        assert_eq!(json["source"], serde_json::json!({"type": "rtsp", "index": 1}));
        assert_eq!(json["inbound_bytes"], 1_005);
        assert_eq!(json["outbound_bytes"], 450);
        assert_eq!(json["inbound_frames_in_error"], 3);
        let none = serde_json::to_value(item(StreamSnapshot { name: "a".into(), sources: vec![], consumers: vec![] }));
        assert!(none.unwrap().get("source").is_none(), "no source runs, none is named");
    }
}
