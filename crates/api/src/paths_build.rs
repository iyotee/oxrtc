//! A stream of the hub as MediaMTX's runtime path (N-PATHS-REGEX PA1): the
//! three states, the source, the readers and the counters, built from one
//! [`StreamSnapshot`].
//!
//! This is the one place that knows how oxrtc's streams map onto MediaMTX's
//! words (`rtspSource`, `rtspSession`, `webRTCSession`...); the hub's own
//! path snapshot (`Hub::paths_snapshot`, step PC6) replaces what it reads and
//! leaves [`item`] and its mapping where they are.
//!
//! The states, as `internal/core/path.go` of 1.21.3 defines them:
//! `available` is "a stream exists" (here: a source delivers tracks now, or
//! its slate plays, and then `online` is false while the source is away);
//! `online` is "a source is attached" (a configured source, even one nobody
//! has asked to start, or a publisher that holds the path) and is the reason a
//! path nobody reads is listed `online: true, available: false`. The three
//! times are `null`: the hub does not date its states yet (ROADMAP, PC6).

use std::hash::{Hash, Hasher};

use oxrtc_core::info::{ConsumerSnapshot, SourceSnapshot, SourceState, StreamSnapshot};

use crate::paths_json::{PathItem, PathReader, PathSource};
use crate::paths_tracks;

/// Whether a source has tracks to read now: it runs, or its slate plays
/// (MediaMTX's `alwaysAvailable` offline segment).
fn readable(source: &SourceSnapshot) -> bool {
    delivering(source) || source.slate_active()
}

/// Whether a source runs.
fn delivering(source: &SourceSnapshot) -> bool {
    matches!(source.state, SourceState::Running | SourceState::Publishing)
}

/// The scheme of a (redacted) source URL, lower-case.
pub(crate) fn scheme(url: &str) -> String {
    url.split_once(':').map_or(url, |(scheme, _)| scheme).to_ascii_lowercase()
}

/// A source the file configures that a publisher does not stand for.
fn is_publisher(source: &SourceSnapshot) -> bool {
    scheme(&source.url) == "publisher"
}

/// MediaMTX's word for the kind of a configured source, `<scheme>Source` for a
/// source only oxrtc has.
pub(crate) fn source_type(scheme: &str) -> String {
    match scheme {
        "rtsp" | "rtsps" | "rtspx" => "rtspSource".to_owned(),
        "rtmp" | "rtmps" | "rtmpx" => "rtmpSource".to_owned(),
        "hls" => "hlsSource".to_owned(),
        "srt" => "srtSource".to_owned(),
        "mpegts" => "mpegtsSource".to_owned(),
        "rtp" => "rtpSource".to_owned(),
        "webrtc" | "whep" | "wheps" => "webRTCSource".to_owned(),
        "moq" => "moqSource".to_owned(),
        "rpicam" => "rpiCameraSource".to_owned(),
        other => format!("{}Source", word(other)),
    }
}

/// MediaMTX's word for the session of a client that publishes over `protocol`.
fn publisher_type(protocol: &str) -> String {
    match protocol {
        "rtsp" => "rtspSession".to_owned(),
        "rtsps" => "rtspsSession".to_owned(),
        "rtmp" => "rtmpConn".to_owned(),
        "rtmps" => "rtmpsConn".to_owned(),
        "srt" => "srtConn".to_owned(),
        "whip" | "webrtc" => "webRTCSession".to_owned(),
        "moq" => "moqSession".to_owned(),
        other => format!("{}Session", word(other)),
    }
}

/// A consumer kind's reader type, `None` for one MediaMTX hides (the server's
/// own: a probe, a preload, a keep-alive, a profiler, a talk line).
fn reader_type(kind: &str) -> Option<String> {
    let first = kind.split('/').next().unwrap_or(kind);
    Some(match first {
        "rtsp" => "rtspSession".to_owned(),
        "rtsps" => "rtspsSession".to_owned(),
        "webrtc" => "webRTCSession".to_owned(),
        "hls" => "hlsSession".to_owned(),
        "rtmp" => "rtmpConn".to_owned(),
        "rtmps" => "rtmpsConn".to_owned(),
        "srt" => "srtConn".to_owned(),
        "moq" => "moqSession".to_owned(),
        "probe" | "preload" | "internal" | "keep" | "still" | "prof" | "talk" | "viewer" => return None,
        other => format!("{}Session", word(other)),
    })
}

/// A scheme or kind as one lower-case alphanumeric word (`ffmpeg`, `mjpeg`).
fn word(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// An id that looks like MediaMTX's (a version 4 UUID) and is the same for the
/// same consumer of the same stream: the stream's name hashed, then the
/// consumer's number.
pub(crate) fn uuid(stream: &str, id: u64) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    stream.hash(&mut hasher);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hasher.finish().to_be_bytes());
    bytes[8..].copy_from_slice(&id.to_be_bytes());
    bytes[6] = 0x40 | (bytes[6] & 0x0f);
    bytes[8] = 0x80 | (bytes[8] & 0x3f);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// The source of the path: the one delivering, else the first the file
/// configures; `None` when the path has none (a `publisher:` entry nobody
/// publishes into, a stream with no source).
fn source_of(snapshot: &StreamSnapshot) -> Option<PathSource> {
    let chosen = snapshot
        .sources
        .iter()
        .find(|s| delivering(s))
        .or_else(|| snapshot.sources.iter().find(|s| !is_publisher(s)))?;
    match (&chosen.publisher, is_publisher(chosen)) {
        (Some(publisher), _) => {
            Some(PathSource { kind: publisher_type(publisher.protocol), id: uuid(&snapshot.name, 0) })
        }
        (None, true) => None,
        (None, false) => Some(PathSource { kind: source_type(&scheme(&chosen.url)), id: String::new() }),
    }
}

fn readers(snapshot: &StreamSnapshot) -> Vec<PathReader> {
    let mut readers: Vec<PathReader> = snapshot
        .consumers
        .iter()
        .filter_map(|c: &ConsumerSnapshot| {
            reader_type(&c.kind).map(|kind| PathReader { kind, id: uuid(&snapshot.name, c.id) })
        })
        .collect();
    readers.sort_by(|a, b| (&a.kind, &a.id).cmp(&(&b.kind, &b.id)));
    readers
}

/// The path of a stream. `conf_name` is the entry of the file it belongs to.
pub(crate) fn item(snapshot: &StreamSnapshot, conf_name: &str) -> PathItem {
    let source = source_of(snapshot);
    // The hub's one definition of a stream a slate stands in for (D215); a
    // configured source that is merely idle has no tracks and no slate.
    let available = snapshot.available();
    // MediaMTX's `isOnline`: a path with a source is online, except that one
    // whose offline segment plays is online only while the real source
    // delivers.
    let slate = snapshot.sources.iter().any(SourceSnapshot::slate_active);
    let online = if slate { snapshot.online() } else { source.is_some() };
    let tracks: Vec<_> = if available {
        snapshot.sources.iter().filter(|s| readable(s)).flat_map(|s| s.tracks.iter()).collect()
    } else {
        Vec::new()
    };
    let counted = |value: u64| if available { value } else { 0 };
    let inbound = counted(snapshot.sources.iter().map(|s| s.bytes).sum());
    let outbound = counted(snapshot.consumers.iter().map(|c| c.bytes).sum());
    PathItem {
        name: snapshot.name.clone(),
        conf_name: conf_name.to_owned(),
        ready: available,
        ready_time: None,
        available,
        available_time: None,
        online,
        online_time: None,
        source,
        tracks: tracks.iter().map(|t| paths_tracks::label(t.codec).to_owned()).collect(),
        tracks2: tracks.iter().map(|t| paths_tracks::track(t)).collect(),
        readers: readers(snapshot),
        inbound_bytes: inbound,
        outbound_bytes: outbound,
        inbound_frames_in_error: counted(snapshot.sources.iter().map(|s| s.rejected).sum()),
        bytes_received: inbound,
        bytes_sent: outbound,
    }
}

#[cfg(test)]
#[path = "paths_build_tests.rs"]
mod tests;
