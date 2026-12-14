//! `GET /api/v1/streams` and `/{name}`, `POST /{name}/restart` and `/kick`
//! (F21C1 WHAT (5) and (7)). The native shape, independent of go2rtc's
//! (`GET /api/streams`, [`crate::streams`]): a stream's three-state summary
//! (MediaMTX's `ready`/`available`/`online`, `defs/api_path.go`), its
//! sources and their tracks, its consumers counted by kind.

use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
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
    /// MediaMTX's three states, read off the same snapshot
    /// (`defs/api_path.go`): `ready`, a source delivers tracks now;
    /// `available`, it has before and may again (recoverable sources,
    /// consumers or aliases waiting); `online`, neither, yet it exists.
    state: &'static str,
    sources: Vec<SourceItem>,
    tracks: Vec<TrackItem>,
    /// Consumers counted by kind (`webrtc`, `rtsp`, `preload`...), MediaMTX
    /// has no such count, go2rtc's `GET /api/streams` lists each instead.
    consumers: std::collections::BTreeMap<String, usize>,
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

#[derive(Debug, Serialize)]
struct TrackItem {
    kind: &'static str,
    codec: &'static str,
    clock_rate: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channels: Option<u16>,
}

fn state_of(snapshot: &StreamSnapshot) -> &'static str {
    let running_now = snapshot.sources.iter().any(|s| matches!(s.state, SourceState::Running | SourceState::Publishing));
    if running_now {
        return "ready";
    }
    let has_run_or_may_again =
        snapshot.sources.iter().any(|s| !s.tracks.is_empty() || !matches!(s.state, SourceState::Failed { .. }));
    if has_run_or_may_again { "available" } else { "online" }
}

fn item(snapshot: StreamSnapshot) -> StreamItem {
    let state = state_of(&snapshot);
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
    let tracks = snapshot
        .sources
        .iter()
        .flat_map(|s| s.tracks.iter())
        .map(|t| {
            let audio = t.kind == oxrtc_core::MediaKind::Audio;
            TrackItem {
                kind: t.kind.as_str(),
                codec: t.codec.as_str(),
                clock_rate: t.clock_rate,
                sample_rate: audio.then_some(t.clock_rate).filter(|r| *r != 0),
                channels: audio.then_some(t.channels).filter(|c| *c != 0),
            }
        })
        .collect();
    let mut consumers = std::collections::BTreeMap::new();
    for consumer in &snapshot.consumers {
        *consumers.entry(consumer.kind.clone()).or_insert(0usize) += 1;
    }
    StreamItem { name: snapshot.name.clone(), state, sources, tracks, consumers }
}

/// `GET /api/v1/streams?page=&per_page=`.
pub(crate) async fn list(State(state): State<ApiState>, uri: Uri) -> Result<Response, Response> {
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
pub(crate) async fn get(State(state): State<ApiState>, Path(name): Path<String>) -> Result<Response, Response> {
    authz::allow(&state, Action::Read)?;
    let stream = state.hub.get(&name).ok_or_else(|| super::fail(StatusCode::NOT_FOUND, "unknown stream"))?;
    Ok(super::ok(&item(stream.snapshot())))
}

/// `POST /api/v1/streams/{name}/restart`: stops its running sources so the
/// hub starts each again at its next demand ([`oxrtc_core::Hub::restart`]) -
/// useful after a camera's reboot; neither reference has it. Never gated on
/// `allow_kick` (it does not end a viewer, unlike `kick`): a stream that
/// stays `allow_stream_changes`'s default refusal for `PUT`/`PATCH`/`DELETE`
/// is still worth reconnecting through this route, so it asks only `Read`.
pub(crate) async fn restart(State(state): State<ApiState>, Path(name): Path<String>) -> Result<Response, Response> {
    authz::allow(&state, Action::Read)?;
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
pub(crate) async fn kick(State(state): State<ApiState>, Path(name): Path<String>, uri: Uri) -> Result<Response, Response> {
    authz::allow(&state, Action::Kick)?;
    let query = Query::of(&uri).map_err(|e| super::fail(StatusCode::BAD_REQUEST, e.message()))?;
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
    use oxrtc_core::{Codec, MediaKind, TrackInfo};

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

    #[test]
    fn state_follows_mediamtx_three_way_split() {
        let ready = StreamSnapshot {
            name: "a".into(),
            sources: vec![source(SourceState::Running, vec![TrackInfo::video(Codec::H264)])],
            consumers: vec![],
        };
        assert_eq!(state_of(&ready), "ready");
        let available = StreamSnapshot {
            name: "a".into(),
            sources: vec![source(SourceState::Idle, vec![TrackInfo::video(Codec::H264)])],
            consumers: vec![],
        };
        assert_eq!(state_of(&available), "available");
        let online = StreamSnapshot {
            name: "a".into(),
            sources: vec![source(SourceState::Failed { error: "no route".into() }, vec![])],
            consumers: vec![],
        };
        assert_eq!(state_of(&online), "online");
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
    fn audio_tracks_carry_sample_rate_and_channels_video_does_not() {
        let snapshot = StreamSnapshot {
            name: "a".into(),
            sources: vec![source(
                SourceState::Running,
                vec![TrackInfo::video(Codec::H265), TrackInfo::audio(Codec::Opus, 48_000, 2)],
            )],
            consumers: vec![],
        };
        let item = item(snapshot);
        assert_eq!(item.tracks[0].kind, MediaKind::Video.as_str());
        assert_eq!(item.tracks[0].sample_rate, None);
        assert_eq!(item.tracks[1].sample_rate, Some(48_000));
        assert_eq!(item.tracks[1].channels, Some(2));
    }
}
