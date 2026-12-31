//! The glue between crates that do not know each other: the API's backend
//! traits over WebRTC and FFmpeg, the FFmpeg crate's publication target over
//! the RTSP server, and a factory that is filled in once the RTSP server is
//! bound.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use oxrtc_api::config::IceServer;
use oxrtc_api::{
    AnswerError, Answered, IceRestart, IceSummary, RawChunks, RawVideo, RawVideoError, ResourceError, SnapshotError,
    Snapshotter, WebRtcAnswerer,
};
use oxrtc_core::jpeg::Shape;
use oxrtc_core::raw_video::RawOptions;
use oxrtc_core::spec::redact;
use oxrtc_core::{
    BoxFuture, ConsumerTag, FactoryCtx, ProducerSink, SourceDriver, SourceFactory, SourceSpec, SpecError, Start, Stream,
};
use oxrtc_ffmpeg::{
    AudioHttp, HttpBody, PublishLease, PublishTarget, RawError, RawStream, RawVideo as Raw, StillError, Stills,
};
use oxrtc_http_client::{Bodies, Body};
use oxrtc_rtsp_server::{PublishHandle, Publishers};
use oxrtc_webrtc::{ResourceError as SessionError, WebRtcServer, WhepError};

/// A factory whose real one is only known later. The `rtsp://` factory needs
/// the RTSP server's port (to recognise its own loopback URLs) and the
/// `ffmpeg:` one its publication tokens, while the server needs the hub,
/// which needs its factories: the hub gets these placeholders, the binary
/// sets them right after binding, before any stream exists.
pub struct LateFactory {
    schemes: &'static [&'static str],
    inner: OnceLock<Arc<dyn SourceFactory>>,
}

impl LateFactory {
    /// A placeholder for `schemes`.
    pub fn new(schemes: &'static [&'static str]) -> Arc<Self> {
        Arc::new(Self { schemes, inner: OnceLock::new() })
    }

    /// Sets the real factory; `false` if it was already set.
    pub fn set(&self, factory: Arc<dyn SourceFactory>) -> bool {
        self.inner.set(factory).is_ok()
    }
}

impl SourceFactory for LateFactory {
    fn schemes(&self) -> &[&'static str] {
        self.schemes
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let factory = self.inner.get().ok_or_else(|| SpecError::Invalid("server not ready".into()))?;
        factory.build(spec, ctx)
    }
}

/// Transcoders publish into the RTSP server on one-time tokens.
pub struct ServerTarget(pub Publishers);

struct ServerLease(PublishHandle);

impl PublishLease for ServerLease {
    fn url(&self) -> String {
        self.0.url()
    }

    fn read_credential(&self) -> Option<(String, String)> {
        self.0.read_credential()
    }
}

impl PublishTarget for ServerTarget {
    fn lease(&self, sink: ProducerSink) -> Box<dyn PublishLease> {
        Box::new(ServerLease(self.0.register(sink)))
    }
}

/// The native sound transcode's WAV input read with the webcams' HTTP
/// client (W5, D37).
pub struct WavBodies(pub Bodies);

struct WavBody(Body);

impl HttpBody for WavBody {
    fn status(&self) -> u16 {
        self.0.status()
    }

    fn content_type(&self) -> Option<&str> {
        self.0.content_type()
    }

    fn chunk(&mut self) -> BoxFuture<'_, Option<Result<Bytes, oxrtc_core::SourceError>>> {
        Box::pin(self.0.chunk())
    }
}

impl AudioHttp for WavBodies {
    fn get(
        &self,
        url: String,
        timeout: std::time::Duration,
    ) -> BoxFuture<'static, Result<Box<dyn HttpBody>, oxrtc_core::SourceError>> {
        let bodies = self.0.clone();
        Box::pin(async move { Ok(Box::new(WavBody(bodies.get(&url, timeout).await?)) as Box<dyn HttpBody>) })
    }
}

/// `POST /api/webrtc` answered by the WebRTC server.
pub struct Answerer(pub Arc<WebRtcServer>, pub oxrtc_webrtc::source::PullDefaults);

/// The API's view of a WHEP failure. Every reason reaches the caller's
/// answer body (and openIVR's log), so a URL in it is redacted.
pub fn answer_error(error: WhepError) -> AnswerError {
    match error {
        WhepError::BadOffer(reason) => AnswerError::BadOffer(redact(&reason)),
        WhepError::NoMatchingCodec(reason) => AnswerError::NoMatchingCodec(redact(&reason)),
        WhepError::SourceUnavailable(reason) => AnswerError::Unavailable(redact(&reason)),
        WhepError::TooManySessions => AnswerError::Busy,
        WhepError::Internal(reason) => AnswerError::Internal(redact(&reason)),
    }
}

/// The API's view of a refused request on a session resource.
pub fn resource_error(error: SessionError) -> ResourceError {
    match error {
        SessionError::NotFound => ResourceError::NotFound,
        SessionError::BadFragment(reason) => ResourceError::Bad(redact(&reason)),
    }
}

/// A `PATCH` of a viewer's or a publisher's session, as the API answers it.
pub async fn trickle(
    server: &WebRtcServer,
    resource: &str,
    fragment: &str,
) -> Result<Option<IceRestart>, ResourceError> {
    let done = server.trickle(resource, fragment).await.map_err(resource_error)?;
    Ok(done.map(|restart| IceRestart { fragment: restart.fragment, ufrag: restart.ufrag }))
}

/// `webrtc.ice_servers` as the WebRTC server takes them.
pub fn ice_servers(servers: &[IceServer]) -> Vec<oxrtc_webrtc::IceServer> {
    servers
        .iter()
        .map(|s| oxrtc_webrtc::IceServer {
            urls: s.urls.clone(),
            username: s.username.clone(),
            credential: s.credential.clone(),
        })
        .collect()
}

/// What every pulled WebRTC session starts from (F29): the servers of
/// `webrtc.ice_servers`, which a source's own `#ice_servers=` adds to, and
/// the three `webrtc.pull_*_timeout_ms` a source's `#stun_timeout=`,
/// `#handshake_timeout=` and `#tracks_timeout=` override.
pub fn pull_defaults(section: &oxrtc_api::config::WebRtcSection) -> oxrtc_core::PeerConfig {
    let mut config = oxrtc_core::PeerConfig {
        ice_servers: pull_ice_servers(&section.ice_servers),
        ..oxrtc_core::PeerConfig::default()
    };
    let filters = &section.pull_filters;
    config.udp_ports = filters.udp_ports;
    config.address_filters = oxrtc_core::AddressFilters {
        interfaces: filters.interfaces.clone().unwrap_or_default(),
        ips: filters.ips.clone().unwrap_or_default(),
        networks: filters.networks.clone().unwrap_or_default(),
        loopback: filters.loopback,
        allow_loopback: false,
    };
    let timeouts = &mut config.timeouts;
    for (key, slot) in [
        (section.pull_stun_timeout_ms, &mut timeouts.stun_gather),
        (section.pull_handshake_timeout_ms, &mut timeouts.handshake),
        (section.pull_tracks_timeout_ms, &mut timeouts.tracks_gather),
        (section.pull_tcp_after_ms, &mut timeouts.tcp_after),
    ] {
        if let Some(ms) = key {
            *slot = std::time::Duration::from_millis(ms);
        }
    }
    config
}

/// The servers of the configuration as the pulled sessions' engine reads
/// them.
fn pull_ice_servers(servers: &[IceServer]) -> Vec<oxrtc_core::IceServer> {
    servers
        .iter()
        .map(|s| {
            let server = oxrtc_core::IceServer::new(s.urls.clone());
            match (&s.username, &s.credential) {
                (Some(user), Some(credential)) => {
                    server.with_credential(user.clone(), oxrtc_core::Secret::new(credential.clone()))
                }
                _ => server,
            }
        })
        .collect()
}

impl WebRtcAnswerer for Answerer {
    fn set_ice_servers(&self, servers: Vec<IceServer>) -> IceSummary {
        // The sessions this server opens as a client follow the same list
        // (D22): the next one started, and each reconnection, reads it.
        self.1.set_ice_servers(pull_ice_servers(&servers));
        let kept = self.0.set_ice_servers(&ice_servers(&servers));
        IceSummary { turn: kept.turn, stun: kept.stun }
    }

    fn answer(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        talk_off: Option<String>,
    ) -> BoxFuture<'static, Result<Answered, AnswerError>> {
        let server = self.0.clone();
        Box::pin(async move {
            let answered = server
                .answer_resource_with(stream, &offer_sdp, remote, user_agent.as_deref(), talk_off.as_deref())
                .await
                .map_err(answer_error)?;
            Ok(Answered {
                sdp: answered.sdp,
                resource: answered.resource,
                mic: answered.mic.map(crate::backends_talk::mic_answer),
            })
        })
    }

    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        let server = self.0.clone();
        Box::pin(async move { trickle(&server, &resource, &fragment).await })
    }

    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        let server = self.0.clone();
        Box::pin(async move { server.close(&resource).await.map_err(resource_error) })
    }
}

/// `GET /api/frame.jpeg` made by FFmpeg.
pub struct Snapshots(pub Arc<Stills>);

/// `GET /api/stream.y4m` made by FFmpeg.
pub struct RawY4m(pub Arc<Raw>);

/// The API's view of a raw video failure, redacted as every reason is.
pub fn raw_error(error: RawError) -> RawVideoError {
    let reason = redact(&error.to_string());
    match error {
        RawError::Busy(_) => RawVideoError::Busy,
        RawError::Subscribe(_) | RawError::Closed | RawError::Timeout(_) | RawError::Unsupported(_) => {
            RawVideoError::Unavailable(reason)
        }
        RawError::Width
        | RawError::Config(_)
        | RawError::Spawn(_)
        | RawError::Ffmpeg(_)
        | RawError::NotY4m(_)
        | RawError::TooLarge { .. } => RawVideoError::Internal(reason),
    }
}

impl RawVideo for RawY4m {
    fn y4m(
        &self,
        stream: Arc<Stream>,
        options: RawOptions,
        tag: ConsumerTag,
    ) -> BoxFuture<'static, Result<Box<dyn RawChunks>, RawVideoError>> {
        let raw = self.0.clone();
        Box::pin(async move {
            let made = raw.y4m(stream, options, tag).await.map_err(raw_error)?;
            Ok(Box::new(Chunks(made)) as Box<dyn RawChunks>)
        })
    }
}

struct Chunks(RawStream);

impl RawChunks for Chunks {
    fn next(&mut self) -> BoxFuture<'_, Option<Bytes>> {
        Box::pin(self.0.next())
    }
}

/// The API's view of a still failure: what the stream cannot give is
/// "unavailable", what went wrong on our side is "internal". The reason
/// (FFmpeg's own words included) is redacted like every other answer.
pub fn snapshot_error(error: StillError) -> SnapshotError {
    let reason = redact(&error.to_string());
    match error {
        StillError::Subscribe(_)
        | StillError::Closed
        | StillError::Timeout(_)
        | StillError::NoKeyframe(_)
        | StillError::Unsupported(_) => SnapshotError::Unavailable(reason),
        StillError::Width
        | StillError::Config(_)
        | StillError::Spawn(_)
        | StillError::Ffmpeg(_)
        | StillError::TooLarge => SnapshotError::Internal(reason),
    }
}

impl Snapshotter for Snapshots {
    fn jpeg(
        &self,
        stream: Arc<Stream>,
        shape: Shape,
        start: Start,
    ) -> BoxFuture<'static, Result<Bytes, SnapshotError>> {
        let stills = self.0.clone();
        Box::pin(async move { stills.jpeg(stream, shape, start).await.map_err(snapshot_error) })
    }
}

#[cfg(test)]
mod tests {
    use oxrtc_core::{Drivers, Hub, Limits, SubscribeError};

    use super::*;

    #[test]
    fn whep_errors_map_one_to_one() {
        assert_eq!(answer_error(WhepError::BadOffer("x".into())), AnswerError::BadOffer("x".into()));
        assert_eq!(answer_error(WhepError::NoMatchingCodec("x".into())), AnswerError::NoMatchingCodec("x".into()));
        assert_eq!(answer_error(WhepError::SourceUnavailable("y".into())), AnswerError::Unavailable("y".into()));
        assert_eq!(answer_error(WhepError::TooManySessions), AnswerError::Busy);
        assert_eq!(answer_error(WhepError::Internal("z".into())), AnswerError::Internal("z".into()));
        let leak = WhepError::SourceUnavailable("rtsp://user:hunter2@10.0.0.2/x: refused".into());
        assert!(!format!("{:?}", answer_error(leak)).contains("hunter2"));
    }

    #[test]
    fn still_errors_split_into_unavailable_and_internal() {
        let unavailable = [
            StillError::Subscribe(SubscribeError::NoMatchingSource),
            StillError::Closed,
            StillError::Timeout(std::time::Duration::from_secs(1)),
            StillError::NoKeyframe(std::time::Duration::from_secs(30)),
            StillError::Unsupported("opus"),
        ];
        for error in unavailable {
            assert!(matches!(snapshot_error(error), SnapshotError::Unavailable(_)));
        }
        let internal =
            [StillError::Width, StillError::Spawn("x".into()), StillError::Ffmpeg("y".into()), StillError::TooLarge];
        for error in internal {
            assert!(matches!(snapshot_error(error), SnapshotError::Internal(_)));
        }
        let leak = StillError::Ffmpeg("rtsp://user:hunter2@10.0.0.2/x: 401".into());
        assert!(!format!("{:?}", snapshot_error(leak)).contains("hunter2"));
    }

    #[test]
    fn the_api_refuses_every_width_the_still_maker_would_refuse() {
        // A width the API lets through but the stills refuse would answer 500, not 400.
        assert_eq!(oxrtc_api::MAX_SNAPSHOT_WIDTH, oxrtc_ffmpeg::MAX_WIDTH);
    }

    #[test]
    fn a_late_factory_refuses_until_set_then_delegates() {
        let late = LateFactory::new(&["rtsp", "rtsps", "rtspx", "rtsp+ws", "rtsps+ws", "rtsp+http", "rtsps+http"]);
        let mut drivers = Drivers::new();
        drivers.register(late.clone());
        let hub = Hub::new(drivers, Limits::default());
        assert!(hub.upsert("cam", &["rtsp://127.0.0.1:9/x"]).is_err(), "refused before the real factory is set");
        let real = oxrtc_rtsp_client::RtspFactory::new(oxrtc_rtsp_client::RtspClientConfig::default());
        assert!(late.set(Arc::new(real.clone())));
        assert!(!late.set(Arc::new(real)), "set once");
        assert!(hub.upsert("cam", &["rtsp://127.0.0.1:9/x"]).is_ok());
        assert_eq!(late.schemes(), ["rtsp", "rtsps", "rtspx", "rtsp+ws", "rtsps+ws", "rtsp+http", "rtsps+http"]);
    }
}
