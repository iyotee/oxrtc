//! The `hls:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "hls.max_sessions",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"64"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"HLS and DASH sessions at once, every client together; one more `stream.m3u8`, `stream.mpd` or `hls` message is refused `503`"##,
    },
    Key {
        path: "hls.max_sessions_per_ip",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"16"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"sessions one address holds"##,
    },
    Key {
        path: "hls.max_waiting",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"128"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"requests waiting at once on every session (a blocking playlist reload, a part not complete yet, a first playlist)"##,
    },
    Key {
        path: "hls.max_waiting_per_ip",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"32"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the same from one address"##,
    },
    Key {
        path: "hls.max_wait_seconds",
        kind: Kind::Int { min: 1, max: Some(55), unit: Unit::Seconds },
        default: Some(r##"30"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the longest a request waits, whatever the segments' length (under the 60 s deadline of the slow routes)"##,
    },
    Key {
        path: "hls.idle_seconds",
        kind: Kind::Int { min: 1, max: Some(3600), unit: Unit::Seconds },
        default: Some(r##"5"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"a session no request has touched for this long ends, or after three of its longest segments when that is longer"##,
    },
];
