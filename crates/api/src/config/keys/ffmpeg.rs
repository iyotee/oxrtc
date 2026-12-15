//! The `ffmpeg:` section's rows of the key registry (F22KY1).

use super::{Key, Kind, Reload, Unit};

pub(super) const KEYS: &[Key] = &[
    Key {
        path: "ffmpeg.bin",
        kind: Kind::Path,
        default: Some(r##"ffmpeg"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the FFmpeg program; without it `$OXRTC_FFMPEG`, else `ffmpeg` from the `PATH`"##,
    },
    Key {
        path: "ffmpeg.max_processes",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Count },
        default: Some(r##"64"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"FFmpeg processes at once, stills included; a source past it fails its start (`ffmpeg: 64 processes already running`, in its `error`) and is retried on its backoff"##,
    },
    Key {
        path: "ffmpeg.max_memory_mib",
        kind: Kind::Int { min: 1, max: None, unit: Unit::Mib },
        default: Some(r##"4096"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"the address space of each FFmpeg, on Linux, where FFmpeg runs confined through `oxrtc-exec`"##,
    },
    Key {
        path: "ffmpeg.native_audio",
        kind: Kind::Bool,
        default: Some(r##"true"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"a sound transcode of G.711 or L16 to Opus, G.711 or L16 is made inside oxrtc, with no FFmpeg; `false` runs FFmpeg for every `ffmpeg:` source"##,
    },
    Key {
        path: "ffmpeg.h265_to_h264",
        kind: Kind::Bool,
        default: Some(r##"true"##),
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"an H.265 camera's picture is encoded in H.264 for a viewer that cannot decode it: a WebRTC browser that offers no H.265 (Edge, Firefox, Home Assistant's own player in them), an MSE page that lists none, or one whose H.265 does not take the camera's profile, tier or level"##,
    },
    Key {
        path: "ffmpeg.<name>",
        kind: Kind::Text,
        default: None,
        secret: false,
        reload: Reload::Restart,
        with: &[],
        summary: r##"an argument template a source names (`#video=<name>`, `#audio=<name>`, `#input=<name>`, `#raw=<name>`): a built-in name replaces go2rtc's template, a new name adds one"##,
    },
];
