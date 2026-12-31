//! What each route of the API needs (F20-AUTH plan 3.4), as data.
//!
//! One row per route pattern as the router registers it; a lane that adds a
//! route adds its row here, and `tests/authz_routes.rs` fails until it does
//! (and for a row whose route is gone, and for a method the router answers
//! that no row lists). The rows say what a credential must be allowed to do;
//! [`super::routes`] turns a row and a request into the checks to run.

pub use oxrtc_core::auth::{Action, Protocol};

/// Where the stream name a check applies to comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Name {
    /// The action is not granted per stream.
    None,
    /// The query parameter of that name.
    Query(&'static str),
    /// The first query parameter when present, else the second: `src`, else
    /// MediaMTX's `path`, as a recording's stream is named (F19).
    QueryEither(&'static str, &'static str),
    /// The query parameter when present, else the answer is a listing
    /// filtered to the names the grant may read (`GET /api/streams?src=x`
    /// reads one stream, `GET /api/streams` lists them).
    QueryOrListing(&'static str),
    /// The query parameter when present, else the name the server derives
    /// from the first `src` (`PUT /api/streams?src=url`).
    QueryOrDerived(&'static str),
    /// The stream a resource of the query names by its id (`DELETE
    /// /api/publish?id=`): the handler finds it, then checks it.
    ById(&'static str),
    /// A path segment, `{id}` in the pattern.
    Param(&'static str),
    /// A listing filtered to the names the grant may read; an Api grant sees
    /// all.
    Listing,
}

/// One thing a credential must be allowed to do for the request to proceed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Check {
    /// The action.
    pub action: Action,
    /// The protocol the request arrives by.
    pub protocol: Protocol,
    /// Where the stream name comes from.
    pub name: Name,
    /// The check applies only when the query holds this key (go2rtc's
    /// `GetOrPatch`: `name=` beside `src=` makes the server open a source).
    pub when_query: Option<&'static str>,
    /// The check does not apply when the query holds this key and no `src`:
    /// the request is a publisher's (`?dst=`), not a viewer's.
    pub unless_alone: Option<&'static str>,
}

/// What a route needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    /// The route authenticates itself, or serves what a login needs.
    Public,
    /// Any valid grant, whatever it allows.
    Grant,
    /// Every check must pass.
    Checks(&'static [Check]),
    /// The id in the URL is a capability the server handed out (WHEP, HLS):
    /// the id and the user that created it, or an Api grant.
    Capability,
    /// The WebSocket: the socket keeps its grant and each message is checked
    /// as the route of its type ([`super::routes::socket_message`]).
    Socket,
    /// The route has its own credential (the profiler's, D152).
    Own,
}

/// A route of the API.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Upper-case methods; one row per pattern and need.
    pub methods: &'static [&'static str],
    /// The pattern as the router registers it (`{id}` is a segment).
    pub pattern: &'static str,
    /// What it needs.
    pub need: Need,
    /// What the check does not say.
    pub note: &'static str,
}

const fn check(action: Action, protocol: Protocol, name: Name) -> Check {
    Check { action, protocol, name, when_query: None, unless_alone: None }
}

const fn only_with(action: Action, protocol: Protocol, name: Name, key: &'static str) -> Check {
    Check { action, protocol, name, when_query: Some(key), unless_alone: None }
}

use Action::{Api, Config, Playback, Pprof, Publish, Read, Streams, Talk};
use Name::{ById, Listing, Param, Query, QueryEither, QueryOrDerived, QueryOrListing};
use Protocol::{Hls, Http, Webrtc};

/// An action no stream is named by: the API as a whole.
const API: &[Check] = &[check(Api, Http, Name::None)];
const CONFIG: &[Check] = &[check(Config, Http, Name::None)];
const PPROF: &[Check] = &[check(Pprof, Http, Name::None)];
/// `src` names the stream (or, on the routes of `GET_OR_PATCH`, a source).
const READ_SRC_HTTP: &[Check] = &[check(Read, Http, Query("src"))];
const READ_SRC_HLS: &[Check] = &[check(Read, Hls, Query("src"))];
/// An offer: `src` is a viewer's (WHEP), `dst` a publisher's (WHIP).
const OFFER: &[Check] = &[
    only_with(Publish, Webrtc, Query("dst"), "dst"),
    Check { action: Read, protocol: Webrtc, name: Query("src"), when_query: None, unless_alone: Some("dst") },
];
/// go2rtc's `GetOrPatch`: `name=` beside `src=` makes the server open the
/// source under that name, which a Read-only grant must not do.
const GET_OR_PATCH: &[Check] = &[only_with(Streams, Http, Query("name"), "name"), check(Read, Http, Query("src"))];
const LIST_READ: &[Check] = &[check(Read, Http, Listing)];
/// A stream's recordings: `src`, else MediaMTX's `path`, names the stream.
const PLAY_RECORDING: &[Check] = &[check(Playback, Http, QueryEither("src", "path"))];
/// The streams that have recordings, by the names the grant may play back.
const LIST_PLAYBACK: &[Check] = &[check(Playback, Http, Listing)];
const LIST_READ_ONE: &[Check] = &[check(Read, Http, QueryOrListing("src"))];
const STREAM_CHANGE: &[Check] =
    &[check(Streams, Http, QueryOrDerived("name")), only_with(Streams, Http, Query("from"), "from")];
const STREAM_DELETE: &[Check] = &[check(Streams, Http, Query("src"))];
/// A push sends the stream out: it changes the server and reads the stream.
const PUSH: &[Check] = &[check(Streams, Http, Query("src")), check(Read, Http, Query("src"))];
const PUSH_LIST: &[Check] = &[check(Streams, Http, Listing)];
const PUSH_STOP: &[Check] = &[check(Streams, Http, ById("id"))];
const PRELOAD: &[Check] = &[check(Read, Http, Query("src"))];
/// A sound played on a camera's speaker (F12C2): `dst` is the stream whose speaker plays.
const TALK_DST: &[Check] = &[check(Talk, Http, Query("dst"))];
const TALK_LIST: &[Check] = &[check(Talk, Http, Listing)];
/// A sender pushing media into a stream over HTTP (F14 TSOUT3): `dst` is the stream it feeds.
const INGEST: &[Check] = &[check(Publish, Http, Query("dst"))];
const SHIM_LIST: &[Check] = &[check(Read, Http, Listing)];
const SHIM_CHANGE: &[Check] = &[check(Streams, Http, Param("id"))];
const SHIM_READ: &[Check] = &[check(Read, Http, Param("id"))];
/// `/api/v1/config/streams/{name}` (F21G3): the stream is the path segment.
const CONFIG_STREAM_READ: &[Check] = &[check(Read, Http, Param("name"))];
const CONFIG_STREAM_CHANGE: &[Check] = &[check(Streams, Http, Param("name"))];
/// MediaMTX's WebRTC URL layout (F11 WHIPR3): the stream is the first segment.
const MTX_PUBLISH: &[Check] = &[check(Publish, Webrtc, Param("name"))];
const MTX_READ: &[Check] = &[check(Read, Webrtc, Param("name"))];
const MTX_HLS: &[Check] = &[check(Read, Hls, Param("name"))];
const SHIM_WEBRTC: &[Check] = &[check(Read, Webrtc, Param("id"))];
const SHIM_HLS: &[Check] = &[check(Read, Hls, Param("id"))];
/// The stream is named by the form's address or the batch's body, which only
/// the handler reads: it makes streams, and (for an offer) reads one.
const SHIM_BODY_CHANGE: &[Check] = &[check(Streams, Http, Name::None)];
const SHIM_BODY_OFFER: &[Check] = &[check(Streams, Http, Name::None), check(Read, Webrtc, Name::None)];

const fn row(methods: &'static [&'static str], pattern: &'static str, need: Need, note: &'static str) -> Row {
    Row { methods, pattern, need, note }
}

const GET: &[&str] = &["GET"];
const POST: &[&str] = &["POST"];
const PUT: &[&str] = &["PUT"];
const GET_POST: &[&str] = &["GET", "POST"];
const ANY_HTTP: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
const GET_DELETE: &[&str] = &["GET", "DELETE"];
const GET_POST_DELETE: &[&str] = &["GET", "POST", "DELETE"];
const PATCH_DELETE: &[&str] = &["PATCH", "DELETE"];

/// Every route of the API, in the order of `routes.rs`.
pub const ROWS: &[Row] = &[
    row(GET, "/api", Need::Grant, "drops the file path and the RTSP address unless the grant allows Api"),
    row(GET, "/api/schemes", Need::Grant, ""),
    row(GET, "/api/openapi.yaml", Need::Grant, ""),
    row(GET, "/api/schema.json", Need::Grant, ""),
    row(GET, "/schema.json", Need::Grant, ""),
    row(
        GET,
        "/api/streams",
        Need::Checks(LIST_READ_ONE),
        "a listing shows the streams the grant may read; ?src= reads one",
    ),
    row(
        PUT,
        "/api/streams",
        Need::Checks(STREAM_CHANGE),
        "name from `name`, else derived from `src`; `from` is a rename",
    ),
    row(&["PATCH"], "/api/streams", Need::Checks(STREAM_CHANGE), "same as PUT"),
    row(
        POST,
        "/api/streams",
        Need::Checks(PUSH),
        "a push; a `dst` naming a stream plays `src` on that stream's speaker (F12C2): the handler then needs Talk on `dst` and api.allow_talk, not Streams",
    ),
    row(&["DELETE"], "/api/streams", Need::Checks(STREAM_DELETE), ""),
    row(
        &["POST", "DELETE"],
        "/api/slate",
        Need::Checks(STREAM_DELETE),
        "a maintenance slate on the stream `src` (F24P3): it changes what the stream's readers see, so a Streams grant on it, as removing it",
    ),
    row(GET, "/api/streams.dot", Need::Checks(API), "the whole graph"),
    row(GET, "/api/publish", Need::Checks(PUSH_LIST), "pushes listed by their stream"),
    row(&["DELETE"], "/api/publish", Need::Checks(PUSH_STOP), "names one by id"),
    row(GET_DELETE, "/api/log", Need::Checks(API), ""),
    row(GET, "/api/stack", Need::Checks(API), ""),
    row(POST, "/api/restart", Need::Checks(API), "also behind api.allow_restart, a cap over any grant"),
    row(POST, "/api/exit", Need::Checks(API), "also behind api.allow_exit, a cap over any grant"),
    row(PUT, "/api/webrtc/ice", Need::Checks(API), ""),
    row(PATCH_DELETE, "/api/webrtc/{id}", Need::Capability, "the id and the creating user, or Api"),
    row(&["DELETE"], "/api/webrtc", Need::Capability, "go2rtc's `?id=`: the id"),
    row(&["OPTIONS"], "/api/webrtc", Need::Grant, "what the endpoint takes"),
    // MediaMTX's WebRTC URL layout, unless `api.mediamtx_routes` is off. A first
    // segment that another route uses never reaches these rows
    // (`routes::row_of`).
    row(POST, "/{name}/whip", Need::Checks(MTX_PUBLISH), "WHIP, MediaMTX's address; Publish on the name"),
    row(POST, "/{name}/whep", Need::Checks(MTX_READ), "WHEP, MediaMTX's address; Read on the name"),
    row(&["OPTIONS"], "/{name}/whip", Need::Grant, "what the endpoint takes"),
    row(&["OPTIONS"], "/{name}/whep", Need::Grant, "what the endpoint takes"),
    row(PATCH_DELETE, "/{name}/whip/{id}", Need::Capability, "the id and the creating user, or Api"),
    row(PATCH_DELETE, "/{name}/whep/{id}", Need::Capability, "the id and the creating user, or Api"),
    row(GET, "/{name}/index.m3u8", Need::Checks(MTX_HLS), "HLS, MediaMTX's address; Read on the name"),
    row(&["GET", "HEAD"], "/{name}/publish", Need::Grant, "the page; what it does is checked on the routes it calls"),
    row(&["GET", "HEAD"], "/{name}/", Need::Grant, "the player page"),
    row(&["GET", "HEAD"], "/{name}", Need::Grant, "a redirect to the player page"),
    row(GET, "/api/ws", Need::Socket, "each message is checked as the route of its type"),
    row(
        GET,
        "/api/recordings",
        Need::Checks(LIST_PLAYBACK),
        "the streams that have recordings, by the names the grant may play back",
    ),
    row(GET, "/api/recordings/segments", Need::Checks(PLAY_RECORDING), "src, else path, names the stream"),
    row(GET, "/api/recordings/list", Need::Checks(PLAY_RECORDING), "src, else path, names the stream"),
    row(GET, "/api/recordings/get", Need::Checks(PLAY_RECORDING), "src, else path, names the stream"),
    row(GET, "/api/preload", Need::Checks(LIST_READ), "listed by the names the grant may read"),
    row(&["PUT", "DELETE"], "/api/preload", Need::Checks(PRELOAD), ""),
    row(POST, "/api/webrtc", Need::Checks(OFFER), "WHEP; `dst=` (WHIP, F11) is Publish on dst"),
    row(GET_POST, "/api/reload", Need::Checks(CONFIG), "status and reload of the file"),
    row(GET, "/api/stream.mp4", Need::Checks(GET_OR_PATCH), "src may name a source: Streams on `name` too"),
    row(GET, "/api/frame.mp4", Need::Checks(READ_SRC_HTTP), ""),
    row(GET, "/api/frame.jpeg", Need::Checks(GET_OR_PATCH), "src may name a source: Streams on `name` too"),
    row(GET, "/api/stream.mjpeg", Need::Checks(READ_SRC_HTTP), ""),
    row(GET, "/api/stream.aac", Need::Checks(READ_SRC_HTTP), ""),
    row(GET, "/api/stream.ts", Need::Checks(READ_SRC_HTTP), ""),
    row(GET, "/api/stream.y4m", Need::Checks(READ_SRC_HTTP), ""),
    row(
        POST,
        "/api/stream.ts",
        Need::Checks(INGEST),
        "a sender pushes MPEG-TS into `dst`; also api.allow_ingest (F14 TSOUT3)",
    ),
    row(
        POST,
        "/api/stream",
        Need::Checks(INGEST),
        "a sender pushes any sniffed format into `dst`; also api.allow_ingest",
    ),
    row(GET, "/api/stream.m3u8", Need::Checks(READ_SRC_HLS), "creates the HLS session the next routes read"),
    row(GET, "/api/stream.mpd", Need::Checks(READ_SRC_HLS), "creates the HLS session the next routes read"),
    row(GET, "/api/hls/playlist.m3u8", Need::Capability, "the session id"),
    row(GET, "/api/hls/init.mp4", Need::Capability, "the session id"),
    row(GET, "/api/hls/segment.m4s", Need::Capability, "the session id"),
    row(GET, "/api/hls/segment.ts", Need::Capability, "the session id"),
    row(GET, "/api/hls/part.m4s", Need::Capability, "the session id"),
    row(GET, "/api/hls/part.ts", Need::Capability, "the session id"),
    row(GET, "/api/hls/manifest.mpd", Need::Capability, "the session id"),
    row(
        &["GET", "POST", "PATCH"],
        "/api/config",
        Need::Checks(CONFIG),
        "also behind api.allow_config_read and allow_config_write",
    ),
    row(
        GET,
        "/api/paths",
        Need::Checks(LIST_READ),
        "MediaMTX's runtime paths, filtered to the names the grant may read",
    ),
    row(
        &["GET", "POST", "PATCH", "PUT", "DELETE"],
        "/api/paths/config",
        Need::Checks(API),
        "the path entries; a change also needs api.allow_path_changes",
    ),
    row(
        &["GET", "PATCH"],
        "/api/paths/defaults",
        Need::Checks(API),
        "pathDefaults; a change also needs api.allow_path_changes",
    ),
    row(GET, "/api/paths/resolve", Need::Checks(API), "the dry run of the path table: creates nothing"),
    row(
        GET,
        "/api/paths/table",
        Need::Checks(API),
        "the path table in match order, with the live streams placed in it",
    ),
    row(GET, "/api/hooks", Need::Checks(API), ""),
    row(GET, "/api/hooks/deliveries", Need::Checks(API), ""),
    row(GET, "/api/hooks/catalog", Need::Checks(API), ""),
    row(POST, "/api/hooks/test", Need::Checks(API), ""),
    row(POST, "/api/hooks/flush", Need::Checks(API), ""),
    row(GET, "/api/ffmpeg", Need::Checks(API), ""),
    row(
        POST,
        "/api/ffmpeg",
        Need::Checks(TALK_DST),
        "plays a file, a live URL or a phrase on `dst`'s speaker; also api.allow_talk (F12C2)",
    ),
    row(GET, "/api/talk", Need::Checks(TALK_LIST), "the sounds playing, by the names the grant may talk to"),
    row(&["DELETE"], "/api/talk", Need::Checks(TALK_DST), "also api.allow_talk"),
    row(GET, "/api/ffmpeg/devices", Need::Checks(API), ""),
    row(GET, "/api/ffmpeg/hardware", Need::Checks(API), ""),
    row(GET, "/api/ffmpeg/files", Need::Checks(API), ""),
    row(
        GET,
        "/api/v1/info",
        Need::Checks(API),
        "the native control API (D99): all of it is the api action, as MediaMTX's",
    ),
    row(GET, "/api/v1/streams", Need::Checks(API), ""),
    row(GET, "/api/v1/streams/{name}", Need::Checks(API), ""),
    row(POST, "/api/v1/streams/{name}/restart", Need::Checks(API), ""),
    row(POST, "/api/v1/streams/{name}/kick", Need::Checks(API), ""),
    row(GET, "/api/v1/listeners", Need::Checks(API), ""),
    row(GET, "/api/v1/limits", Need::Checks(API), ""),
    row(GET, "/api/v1/diagnostics", Need::Checks(CONFIG), "holds the configuration: also behind api.allow_config_read"),
    row(GET, "/api/v1/config/streams", Need::Checks(LIST_READ), "F21G3, D189: listed by the names the grant may read"),
    row(GET, "/api/v1/config/streams/{name}", Need::Checks(CONFIG_STREAM_READ), ""),
    row(
        &["PUT", "PATCH", "DELETE"],
        "/api/v1/config/streams/{name}",
        Need::Checks(CONFIG_STREAM_CHANGE),
        "also behind api.allow_stream_changes; ?persist=true also api.allow_config_write",
    ),
    row(GET, "/api/v1/config/history", Need::Checks(API), "every stream's changes: the api action"),
    row(
        POST,
        "/api/v1/config/rollback",
        Need::Checks(API),
        "names a stream only through the history's number: the api action, also api.allow_stream_changes",
    ),
    row(POST, "/api/v1/config/validate", Need::Checks(API), "applies nothing"),
    row(
        GET,
        "/v3/info",
        Need::Checks(API),
        "MediaMTX's control API (F21C3, D177): every route is the api action, as MediaMTX's own, whatever the path",
    ),
    row(GET, "/v3/paths/list", Need::Checks(API), ""),
    row(GET, "/v3/paths/get/{*name}", Need::Checks(API), ""),
    row(GET, "/v3/paths/get/", Need::Checks(API), ""),
    row(GET, "/v3/paths/forward-dests/list", Need::Checks(API), ""),
    row(GET, "/v3/paths/forward-dests/get", Need::Checks(API), ""),
    row(GET, "/v3/paths/forward/list", Need::Checks(API), ""),
    row(GET, "/v3/paths/forward/get", Need::Checks(API), ""),
    row(GET, "/v3/paths/static-sources/get/{*name}", Need::Checks(API), ""),
    row(GET, "/v3/paths/static-sources/get/", Need::Checks(API), ""),
    row(GET, "/api/v1/profile", Need::Checks(PPROF), "present when `profiling:` is on"),
    row(GET, "/metrics", Need::Own, "the metrics page's own credential, which reads nothing else (D166)"),
    row(GET, "/debug/pprof", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/profile", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/heap", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/threadcreate", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/cmdline", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/symbol", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/allocs", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/goroutine", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/block", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/mutex", Need::Own, "the profiler's own credential (D152)"),
    row(GET, "/debug/pprof/trace", Need::Own, "the profiler's own credential (D152)"),
    row(ANY_HTTP, "/onvif", Need::Own, "the ONVIF device's own credential: WS-Security, HTTP Digest or Basic (D199)"),
    row(ANY_HTTP, "/onvif/", Need::Own, "the ONVIF device's own credential (D199)"),
    row(ANY_HTTP, "/onvif/{*name}", Need::Own, "the ONVIF device's own credential (D199)"),
    row(GET_POST, "/api/login", Need::Public, "checks the credential itself (D58)"),
    row(POST, "/api/logout", Need::Public, "ends the session the cookie names (D58)"),
    row(GET, "/api/auth/whoami", Need::Grant, "who the credential is and what it may do (F20H3)"),
    // RTSPtoWeb's routes, when `api.rtsp_to_web` allows (HASSHM1).
    row(GET, "/static", Need::Grant, "RTSPtoWeb's heartbeat"),
    // The older server's routes come before `/stream/{id}/...`: `receiver`
    // and `codec` are no stream ids (HASSHM2).
    row(
        POST,
        "/stream",
        Need::Checks(SHIM_BODY_OFFER),
        "the form's address names the stream (rtspw_<hash>), made when none reads it",
    ),
    row(POST, "/stream/receiver/{id}", Need::Checks(SHIM_WEBRTC), "an offer for a stream that exists"),
    row(GET, "/stream/codec/{id}", Need::Checks(SHIM_READ), ""),
    row(POST, "/streams/multi/control/add", Need::Checks(SHIM_BODY_CHANGE), "the ids are the body's"),
    row(POST, "/streams/multi/control/delete", Need::Checks(SHIM_BODY_CHANGE), "the ids are the body's"),
    row(
        GET,
        "/stream/{id}/channel/{channel}/hls/live/index.m3u8",
        Need::Checks(SHIM_HLS),
        "a redirect to /api/stream.m3u8",
    ),
    row(
        GET,
        "/stream/{id}/channel/{channel}/hlsll/live/index.m3u8",
        Need::Checks(SHIM_HLS),
        "a redirect to /api/stream.m3u8",
    ),
    row(GET, "/streams", Need::Checks(SHIM_LIST), "listed by the names the grant may read"),
    row(POST, "/stream/{id}/add", Need::Checks(SHIM_CHANGE), ""),
    row(POST, "/stream/{id}/edit", Need::Checks(SHIM_CHANGE), ""),
    row(GET_POST_DELETE, "/stream/{id}/delete", Need::Checks(SHIM_CHANGE), "RTSPtoWeb changes with a GET"),
    row(GET, "/stream/{id}/reload", Need::Checks(SHIM_CHANGE), "restarts the stream"),
    row(GET, "/stream/{id}/info", Need::Checks(SHIM_READ), ""),
    row(POST, "/stream/{id}/channel/{channel}/add", Need::Checks(SHIM_CHANGE), ""),
    row(POST, "/stream/{id}/channel/{channel}/edit", Need::Checks(SHIM_CHANGE), ""),
    row(
        GET_POST_DELETE,
        "/stream/{id}/channel/{channel}/delete",
        Need::Checks(SHIM_CHANGE),
        "RTSPtoWeb changes with a GET",
    ),
    row(GET, "/stream/{id}/channel/{channel}/reload", Need::Checks(SHIM_CHANGE), "restarts the channel"),
    row(GET, "/stream/{id}/channel/{channel}/info", Need::Checks(SHIM_READ), ""),
    row(GET, "/stream/{id}/channel/{channel}/codec", Need::Checks(SHIM_READ), ""),
    row(POST, "/stream/{id}/channel/{channel}/webrtc", Need::Checks(SHIM_WEBRTC), "an offer"),
];
