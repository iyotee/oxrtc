//! The value parsers of `always_available:` (F24P1): one function per kind of
//! key, each refusal naming the key and never the value (a value may be a
//! path or a sentence the operator wrote).

use oxrtc_core::gap::{MAX_HEIGHT, MAX_TEXT_BYTES, MAX_WIDTH};
use oxrtc_core::{Codec, GapText, MediaKind, TrackInfo};
use serde_norway::Value;

use super::ConfigError;

/// The longest duration a key takes: ten minutes.
pub const MAX_MS: u64 = 600_000;
/// The longest `file` or `image` path.
pub const MAX_PATH_BYTES: usize = 4096;
/// The most tracks a slate carries.
pub const MAX_TRACKS: usize = 8;
/// The sample rates a sound track takes (MediaMTX's floor of 8000 Hz).
pub const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 8000..=192_000;
/// The channels a sound track takes.
pub const CHANNELS: std::ops::RangeInclusive<u16> = 1..=8;

pub(super) fn invalid(path: &str, expected: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {expected}"))
}

/// A whole number of milliseconds from `min` to [`MAX_MS`], or `None` for an
/// empty value.
pub(super) fn millis(value: &Value, path: &str, min: u64) -> Result<Option<u64>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64() {
            Some(ms) if (min..=MAX_MS).contains(&ms) => Ok(Some(ms)),
            _ => Err(invalid(path, &format!("a whole number from {min} to {MAX_MS}"))),
        },
        _ => Err(invalid(path, &format!("a whole number from {min} to {MAX_MS}"))),
    }
}

/// `true` or `false`, or `None` for an empty value.
pub(super) fn flag(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

/// A whole number from `min` to `max`, or `None` for an empty value.
pub(super) fn number(value: &Value, path: &str, min: u32, max: u32) -> Result<Option<u32>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(invalid(path, &format!("a whole number from {min} to {max}"))),
        },
        _ => Err(invalid(path, &format!("a whole number from {min} to {max}"))),
    }
}

/// A picture width, in pixels.
pub(super) fn width(value: &Value, path: &str) -> Result<Option<u32>, ConfigError> {
    number(value, path, 16, MAX_WIDTH)
}

/// A picture height, in pixels.
pub(super) fn height(value: &Value, path: &str) -> Result<Option<u32>, ConfigError> {
    number(value, path, 16, MAX_HEIGHT)
}

/// A picture rate, in pictures a second.
pub(super) fn fps(value: &Value, path: &str) -> Result<Option<u32>, ConfigError> {
    number(value, path, 1, 30)
}

/// `#rrggbb`, or `None` for an empty value (`#` starts a YAML comment: the
/// colour is quoted).
pub(super) fn colour(value: &Value, path: &str) -> Result<Option<[u8; 3]>, ConfigError> {
    let expected = || invalid(path, "a colour as #rrggbb (quoted)");
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii()).ok_or_else(expected)?;
            let mut rgb = [0u8; 3];
            for (byte, pair) in rgb.iter_mut().zip(hex.as_bytes().chunks(2)) {
                let digits = std::str::from_utf8(pair).map_err(|_| expected())?;
                *byte = u8::from_str_radix(digits, 16).map_err(|_| expected())?;
            }
            Ok(Some(rgb))
        }
        _ => Err(expected()),
    }
}

/// `codec`: `same` (the source's), `h264`, `h265` or `jpeg`.
pub(super) fn codec(value: &Value, path: &str) -> Result<Option<Option<Codec>>, ConfigError> {
    let expected = || invalid(path, "same, h264, h265 or jpeg");
    match value {
        Value::Null => Ok(None),
        Value::String(name) if name.eq_ignore_ascii_case("same") => Ok(Some(None)),
        Value::String(name) => match Codec::parse(name) {
            Some(c @ (Codec::H264 | Codec::H265 | Codec::Jpeg)) => Ok(Some(Some(c))),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

/// A path of at most [`MAX_PATH_BYTES`], or `None` for an empty value.
pub(super) fn file_path(value: &Value, path: &str) -> Result<Option<std::path::PathBuf>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(p) if !p.is_empty() && p.len() <= MAX_PATH_BYTES && !p.contains('\0') => {
            Ok(Some(std::path::PathBuf::from(p)))
        }
        _ => Err(invalid(path, &format!("a path of 1 to {MAX_PATH_BYTES} bytes"))),
    }
}

/// One text of at most [`MAX_TEXT_BYTES`].
fn one_text(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.len() <= MAX_TEXT_BYTES => Ok(Some(text.clone())),
        _ => Err(invalid(path, &format!("a text of at most {MAX_TEXT_BYTES} bytes"))),
    }
}

/// `text`: one sentence for every cause, or a map of `connecting`, `offline`
/// (`away`), `refused`, `failed` and `forced`. Unknown keys of the map are
/// warned about in `said`.
pub(super) fn text(value: &Value, path: &str, said: &mut Vec<String>) -> Result<GapText, ConfigError> {
    let mut out = GapText::default();
    match value {
        Value::Null => {}
        Value::String(_) => {
            let all = one_text(value, path)?;
            out = GapText {
                connecting: all.clone(),
                away: all.clone(),
                refused: all.clone(),
                failed: all.clone(),
                forced: all,
            };
        }
        Value::Mapping(map) => {
            for (key, value) in map {
                let Some(name) = key.as_str() else {
                    said.push(format!("non-string key in {path} ignored"));
                    continue;
                };
                let at = format!("{path}.{}", name.chars().take(32).collect::<String>());
                match name {
                    "connecting" => out.connecting = one_text(value, &at)?,
                    "offline" | "away" => out.away = one_text(value, &at)?,
                    "refused" => out.refused = one_text(value, &at)?,
                    "failed" => out.failed = one_text(value, &at)?,
                    "forced" => out.forced = one_text(value, &at)?,
                    _ => said.push(format!("unknown key {at} ignored")),
                }
            }
        }
        _ => return Err(invalid(path, "a text or a map of texts by cause")),
    }
    Ok(out)
}

/// A track's own keys, in oxrtc's spelling and MediaMTX's.
struct TrackKeys {
    codec: Option<String>,
    sample_rate: Option<u32>,
    channels: Option<u16>,
    mu_law: Option<bool>,
}

fn track_keys(item: &Value, path: &str) -> Result<TrackKeys, ConfigError> {
    let mut keys = TrackKeys { codec: None, sample_rate: None, channels: None, mu_law: None };
    match item {
        Value::String(name) => keys.codec = Some(name.clone()),
        Value::Mapping(map) => {
            for (key, value) in map {
                let at = format!("{path}.{}", key.as_str().unwrap_or("?").chars().take(32).collect::<String>());
                match key.as_str() {
                    Some("codec") => {
                        keys.codec = Some(value.as_str().ok_or_else(|| invalid(&at, "a codec name"))?.to_owned());
                    }
                    Some("sample_rate" | "sampleRate") => {
                        let n = number(value, &at, *SAMPLE_RATES.start(), *SAMPLE_RATES.end())?;
                        keys.sample_rate = n;
                    }
                    Some("channels" | "channelCount") => {
                        let n = number(value, &at, 1, u32::from(*CHANNELS.end()))?;
                        keys.channels = n.and_then(|n| u16::try_from(n).ok());
                    }
                    Some("mu_law" | "muLaw") => keys.mu_law = flag(value, &at)?,
                    _ => return Err(invalid(path, "the keys codec, sample_rate, channels and mu_law")),
                }
            }
        }
        _ => return Err(invalid(path, "a codec name or a map with a codec")),
    }
    Ok(keys)
}

/// One track of `tracks`: a codec name, or a map; MediaMTX's spellings
/// (`H264`, `MPEG4Audio`, `G711` with `muLaw`, `LPCM`) are read, with its
/// constraints: a sound track that carries its own rate says its sample rate
/// and channels, Opus none.
fn track(item: &Value, path: &str) -> Result<TrackInfo, ConfigError> {
    let keys = track_keys(item, path)?;
    let name = keys.codec.as_deref().ok_or_else(|| invalid(path, "a codec"))?.to_ascii_lowercase();
    let codec = match name.as_str() {
        "g711" => {
            if keys.mu_law.unwrap_or(false) {
                Codec::Pcmu
            } else {
                Codec::Pcma
            }
        }
        "mpeg4audio" => Codec::Aac,
        "lpcm" => Codec::L16,
        other => Codec::parse(other).ok_or_else(|| {
            invalid(
                path,
                "h264, h265, jpeg, av1, vp9, opus, aac, pcma, pcmu, l16 (or MediaMTX's G711, MPEG4Audio, LPCM)",
            )
        })?,
    };
    if keys.mu_law.is_some() && name != "g711" {
        return Err(invalid(path, "mu_law only with the codec g711"));
    }
    match (codec.kind(), codec) {
        (MediaKind::Video, Codec::H264 | Codec::H265 | Codec::Jpeg | Codec::Av1 | Codec::Vp9) => {
            if keys.sample_rate.is_some() || keys.channels.is_some() {
                return Err(invalid(path, "no sample_rate or channels on a video codec"));
            }
            Ok(TrackInfo::video(codec))
        }
        (_, Codec::Opus) => {
            if keys.sample_rate.is_some() || keys.channels.is_some() {
                return Err(invalid(path, "no sample_rate or channels on opus (48000 Hz, 2 channels)"));
            }
            Ok(TrackInfo::audio(Codec::Opus, 48_000, 2))
        }
        (_, Codec::Pcma | Codec::Pcmu) => {
            Ok(TrackInfo::audio(codec, keys.sample_rate.unwrap_or(8000), keys.channels.unwrap_or(1)))
        }
        (_, Codec::Aac | Codec::L16) => {
            let (Some(rate), Some(channels)) = (keys.sample_rate, keys.channels) else {
                return Err(invalid(path, "sample_rate and channels on this codec"));
            };
            if codec == Codec::Aac && rate < 22_050 {
                return Err(invalid(path, "a sample_rate of at least 22050 on aac"));
            }
            Ok(TrackInfo::audio(codec, rate, channels))
        }
        _ => Err(invalid(path, "a codec a slate can carry")),
    }
}

/// `tracks`: one to [`MAX_TRACKS`] tracks, at most one video.
pub(super) fn tracks(value: &Value, path: &str) -> Result<Option<Vec<TrackInfo>>, ConfigError> {
    let items = match value {
        Value::Null => return Ok(None),
        Value::Sequence(items) if (1..=MAX_TRACKS).contains(&items.len()) => items,
        _ => return Err(invalid(path, &format!("a list of 1 to {MAX_TRACKS} tracks"))),
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        out.push(track(item, &format!("{path}[{i}]"))?);
    }
    if out.iter().filter(|t| t.kind == MediaKind::Video).count() > 1 {
        return Err(invalid(path, "at most one video track"));
    }
    Ok(Some(out))
}
