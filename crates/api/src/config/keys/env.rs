//! The `env:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload};

pub(super) const KEYS: &[Key] = &[Key {
    path: "env.<NAME>",
    kind: Kind::Text,
    default: None,
    secret: false,
    reload: Reload::Restart,
    with: &[],
    summary: r##"what `${NAME}` becomes where no `env:` of an earlier file already gave it; hidden from the log"##,
}];
