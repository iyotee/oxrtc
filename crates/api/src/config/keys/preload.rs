//! The `preload:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload};

pub(super) const KEYS: &[Key] = &[Key {
    path: "preload.<name>",
    kind: Kind::Text,
    default: None,
    secret: false,
    reload: Reload::Restart,
    with: &[],
    summary: r##"the query of `PUT /api/preload`: `video`, `audio`, `video=h264&audio=opus`; empty is video and audio, any codec"##,
}];
