//! The `publish:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "publish.<name>",
        kind: Kind::OneOrMany(&Kind::Text),
        default: None,
        secret: true,
        reload: Reload::Restart,
        with: &[],
        summary: r##"pushes the stream to each address from the start, and starts it again whenever it ends ([ARCHITECTURE.md](ARCHITECTURE.md): 500 ms doubling to 30 s; 30 s to 10 min after refused credentials; 5 s to 1 min after a refused publication)"##,
    },
    Key {
        path: "publish.max_per_stream",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"8"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"pushes of one stream, those added by the API included (oxrtc only)"##,
    },
    Key {
        path: "publish.max_total",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"64"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"pushes of the server (oxrtc only)"##,
    },
];
