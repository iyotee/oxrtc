//! Opening a session, or joining the one a query shares (D81).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use oxrtc_core::{CancellationToken, ConsumerClass, ConsumerTag, PerIpPermit, Stream};

use super::playlist::Kind;
use super::session::Session;
use super::window::Settings;
use crate::ApiState;
use crate::fmp4::container::{HlsMp4, Ts};
use crate::fmp4::{FeedOf, Wish};
use crate::routes::{Fail, text};

/// go2rtc's names for these consumers, which `/api/streams` lists.
pub const FMP4_KIND: &str = "hls/fmp4";
/// The MPEG-TS one.
pub const TS_KIND: &str = "hls/mpegts";

/// What opening a session reads from its request (or its socket).
pub(crate) struct Asked {
    pub remote: Option<std::net::SocketAddr>,
    pub agent: Option<String>,
    pub shutdown: CancellationToken,
    pub class: ConsumerClass,
    /// The key of the session every request with it reads (`Hls::dash`).
    pub share: Option<String>,
}

/// Opens a session of `kind` on `stream`, its feed running, and waits for
/// its codecs (`wait` at most). `asked.share` names the session that every
/// request with it reads: the live one is joined, else the new one is
/// registered under it in the same step, so that readers arriving together
/// open one.
pub(crate) async fn open(
    state: &ApiState,
    stream: Arc<Stream>,
    asked: Asked,
    kind: Kind,
    wish: Wish,
    settings: Settings,
    wait: Duration,
) -> Result<Arc<Session>, Fail> {
    let remote = asked.remote;
    let name = if kind == Kind::Fmp4 { FMP4_KIND } else { TS_KIND };
    let stream_name = stream.name().to_owned();
    let idle = state.hls.limits.idle;
    // The cutting is the configuration's (`hls.segment_ms`, `hls.part_ms`, `hls.segment_count`).
    let settings = settings.cut_by(&state.hls.limits);
    let make = |id: String, permit: PerIpPermit| Session::new(id, kind, stream_name, permit, settings, idle);
    let opened = match asked.share.as_deref() {
        Some(key) => state.hls.join_or_open(key, remote, make),
        None => state.hls.open(remote, make).map(|session| (session, true)),
    };
    let (session, new) = opened.map_err(|e| text(StatusCode::SERVICE_UNAVAILABLE, e))?;
    if !new {
        return started(state, session, wait, name).await;
    }
    let mut tag = ConsumerTag::new(name).with_class(asked.class).pooled();
    if let Some(remote) = remote {
        tag = tag.with_remote(remote.to_string());
    }
    if let Some(agent) = &asked.agent {
        tag = tag.with_user_agent(agent);
    }
    let shutdown = asked.shutdown;
    let epoch_wall = SystemTime::now().checked_sub(state.hub.epoch().elapsed()).unwrap_or(SystemTime::UNIX_EPOCH);
    let held = state.hub.output_memory().map(|b| b.hold());
    let (hls, task, id) = (state.hls.clone(), session.clone(), session.id.clone());
    match kind {
        Kind::Fmp4 => {
            let feed = FeedOf::<HlsMp4>::start(stream, wish, tag, "hls");
            tokio::spawn(async move {
                task.run(feed, epoch_wall, shutdown, held).await;
                hls.remove(&id);
            });
        }
        Kind::Ts => {
            let feed = FeedOf::<Ts>::start(stream, wish, tag, "hls");
            tokio::spawn(async move {
                task.run(feed, epoch_wall, shutdown, held).await;
                hls.remove(&id);
            });
        }
    }
    started(state, session, wait, name).await
}

/// `session` once it has its codecs, or why it will not.
async fn started(state: &ApiState, session: Arc<Session>, wait: Duration, name: &str) -> Result<Arc<Session>, Fail> {
    session.wait(wait, |s| s.codecs.is_some() || s.ended.is_some()).await;
    if let Some(reason) = session.read(|s| if s.codecs.is_some() { None } else { Some(s.ended.clone()) }) {
        state.hls.remove(&session.id);
        let reason = reason.unwrap_or_else(|| "the stream gave no tracks in time".to_owned());
        let fail = text(StatusCode::INTERNAL_SERVER_ERROR, reason);
        tracing::warn!(stream = %session.stream, "api: hls failed: {}", fail.message());
        return Err(fail);
    }
    tracing::debug!(stream = %session.stream, kind = name, "api: hls session started");
    Ok(session)
}
