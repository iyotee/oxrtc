//! The `sources:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "sources.udp_read_buffer_kib",
        kind: Kind::Int { min: 0, max: Some(262144), unit: Unit::Kib },
        default: Some(r##"4096"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the receive buffer asked for each UDP listener: 4 MiB holds about 1.6 s of a 20 Mbit/s stream while the server is busy elsewhere"##,
    },
    Key {
        path: "sources.max_listeners",
        kind: Kind::Int { min: 1, max: Some(1024), unit: Unit::Count },
        default: Some(r##"64"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"listening sockets held at once, every listening source together; the next one is refused with `at most N listening sources at once` and the source retries as any source does"##,
    },
    Key {
        path: "sources.hls_allow_private_targets",
        kind: Kind::Bool,
        default: Some(r##"false"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"an HLS playlist may name a target in a more private network than itself"##,
    },
];
