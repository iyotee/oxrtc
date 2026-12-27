//! The `paths:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload};

pub(super) const KEYS: &[Key] = &[Key {
    path: "paths.<name>",
    kind: Kind::Section,
    default: None,
    secret: false,
    reload: Reload::Restart,
    with: &[],
    summary: r##"one path: a plain name, a name that starts with `~` (a regular expression) or `all_others`; its keys are [PATHS.md](PATHS.md)'s"##,
}];
