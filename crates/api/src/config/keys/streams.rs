//! The `streams:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload};

pub(super) const KEYS: &[Key] = &[Key {
    path: "streams.<name>",
    kind: Kind::OneOrMany(&Kind::Text),
    default: None,
    secret: true,
    reload: Reload::Restart,
    with: &[],
    summary: r##"a stream and its sources, tried by what the reader can take ([SOURCES.md](SOURCES.md))"##,
}];
