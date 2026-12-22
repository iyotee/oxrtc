//! The `vendors:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload};

pub(super) const KEYS: &[Key] = &[Key {
    path: "vendors.<name>.base_url",
    kind: Kind::Url,
    default: None,
    secret: false,
    reload: Reload::Restart,
    with: &[],
    summary: r##"overrides the built-in API host the driver named `<name>` (`ring`, `wyze`, `xiaomi`...) uses, for every request it makes"##,
}];
