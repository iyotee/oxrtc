//! The `profiling:` section's rows of the key registry (F21D2, D152).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "profiling.enabled",
        kind: Kind::Bool,
        default: Some(r##"false"##),
        secret: false,
        reload: Reload::Restart,
        with: &[("profiling.token", "tok")],
        summary: r##"whether the `/debug/pprof` routes and `GET /api/v1/profile` exist; off, they answer `404`"##,
    },
    Key {
        path: "profiling.listen",
        kind: Kind::Text,
        default: None,
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"empty: the routes are on the API's own listener under `/debug/pprof`"##,
    },
    Key {
        path: "profiling.token",
        kind: Kind::Text,
        default: None,
        secret: true,
        reload: Reload::Restart,
        with: &[],
        summary: r##"a bearer token for the profiler alone: `Authorization: Bearer <token>`"##,
    },
    Key {
        path: "profiling.username",
        kind: Kind::Text,
        default: None,
        secret: false,
        reload: Reload::Restart,
        with: &[("profiling.password", "secret")],
        summary: r##"HTTP Basic user name for the profiler (`go tool pprof http://user:pass@host:9999/debug/pprof/heap`); needs `profiling.password`"##,
    },
    Key {
        path: "profiling.password",
        kind: Kind::Text,
        default: None,
        secret: true,
        reload: Reload::Restart,
        with: &[("profiling.username", "user")],
        summary: r##"its password; needs `profiling.username`"##,
    },
    Key {
        path: "profiling.max_seconds",
        kind: Kind::Int { min: 1, max: Some(60), unit: Unit::Seconds },
        default: Some(r##"60"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the longest capture: `seconds=N` above it is `400`, never a capture of that length"##,
    },
    Key {
        path: "profiling.allow_unauthenticated",
        kind: Kind::Bool,
        default: Some(r##"false"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the explicit opt-in to a profiler with no credential, said in the log at every start"##,
    },
];
