//! The `app:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "app.reload_min_interval_ms",
        kind: Kind::Int { min: 0, max: Some(3600000), unit: Unit::Millis },
        default: Some(r##"1000"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"at most one reload runs per interval: `POST /api/reload` asked sooner is answered `429` with `Retry-After`"##,
    },
    Key {
        path: "app.watch",
        kind: Kind::Bool,
        default: Some(r##"true"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the files are watched and reloaded when they change"##,
    },
    Key {
        path: "app.watch_poll_ms",
        kind: Kind::Int { min: 100, max: Some(60000), unit: Unit::Millis },
        default: Some(r##"500"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"how often the watcher looks at each file"##,
    },
    Key {
        path: "app.strict",
        kind: Kind::Bool,
        default: Some(r##"false"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"an unknown key or a `${NAME}` that is not set is an error, not a warning (MediaMTX's strictness; `--strict` sets it)"##,
    },
    Key {
        path: "app.watch_settle_ms",
        kind: Kind::Int { min: 0, max: Some(10000), unit: Unit::Millis },
        default: Some(r##"300"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"a changed file must stay as it is for this long before it is read"##,
    },
];
