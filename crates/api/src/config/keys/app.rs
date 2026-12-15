//! The `app:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[Key {
    path: "app.reload_min_interval_ms",
    kind: Kind::Int { min: 0, max: Some(3600000), unit: Unit::Millis },
    default: Some(r##"1000"##),
    secret: false,
    reload: Reload::Restart,
    with: &[],
    summary: r##"at most one reload runs per interval: `POST /api/reload` asked sooner is answered `429` with `Retry-After`"##,
}];
