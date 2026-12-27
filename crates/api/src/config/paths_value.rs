//! The value syntax of `paths:` and `pathDefaults:`: MediaMTX 1.21.3's own,
//! measured on `mediamtx --validate-conf` (plan N-PATHS-REGEX, M3).
//!
//! Booleans are the YAML 1.1 words (`yes no on off true false`, in their
//! three usual spellings), durations are strings with Go's units and a day
//! unit, sizes are `50M`/`3GB`, and a number is a number: `"3"` is not one.
//! An error names the key and the rule, never the value: a source or a hook
//! holds a password.

use serde_norway::Value;

use super::ConfigError;
use super::paths_keys::Kind;

/// The most items a list of a path holds (forward destinations, tracks,
/// sources, networks): a bound the parser answers for.
pub const MAX_LIST_ITEMS: usize = 64;
/// The most forward destinations one path holds.
pub const MAX_FORWARDS: usize = 32;
/// The most always-available tracks one path holds.
pub const MAX_TRACKS: usize = 64;
/// The most sources (`sources:`) one path holds.
pub const MAX_SOURCES: usize = 8;
/// The word the API puts where a secret was: refused as a value, so that a
/// round trip through the API keeps the secret (M9).
pub const REDACTED: &str = "<redacted>";

/// One value of a path key, typed by its [`Kind`].
#[derive(Clone, PartialEq, Eq)]
pub enum PathValue {
    /// A boolean.
    Bool(bool),
    /// A whole number (may be negative).
    Int(i64),
    /// A float, as its IEEE bits (so that a path configuration is `Eq`).
    Float(u64),
    /// A string (a source, a command, a name from a closed set).
    Text(String),
    /// A duration in nanoseconds (Go's `time.Duration`).
    Duration(i64),
    /// A size in bytes.
    Size(u64),
    /// A list of whole numbers.
    Uints(Vec<u64>),
    /// A list of floats, as bits.
    Floats(Vec<u64>),
    /// A list of strings (networks, sources, hosts).
    Strings(Vec<String>),
    /// A list of records (forward destinations, tracks): key and value.
    Records(Vec<Vec<(String, PathValue)>>),
}

impl PathValue {
    /// The boolean, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The text, if this is one.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    /// The duration in nanoseconds, if this is one.
    pub fn as_duration(&self) -> Option<i64> {
        match self {
            Self::Duration(d) => Some(*d),
            _ => None,
        }
    }

    /// The whole number, if this is one.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            _ => None,
        }
    }
}

fn bad(path: &str, expected: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {expected}"))
}

/// A boolean as MediaMTX reads one: `true`/`True`/`TRUE`, `yes`/`Yes`/`YES`,
/// `on`/`On`/`ON` and their opposites (`tRuE`, `y`, `1` and `maybe` are
/// refused). The YAML parser here reads a bare `true` as a boolean and a
/// quoted `"true"` as a string; the quoted word `"yes"` cannot be told from
/// the bare one, so it is accepted (the one place this reads more than
/// MediaMTX: D(D)).
pub fn parse_bool(value: &Value, path: &str) -> Result<bool, ConfigError> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::String(s) => match s.as_str() {
            "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Ok(true),
            "no" | "No" | "NO" | "off" | "Off" | "OFF" => Ok(false),
            _ => Err(bad(path, "a boolean (yes, no, on, off, true or false)")),
        },
        _ => Err(bad(path, "a boolean (yes, no, on, off, true or false)")),
    }
}

/// A whole number: `3`, `3.0` and `0x10` read, `1.5` and the string `"3"`
/// do not (measured).
pub fn parse_int(value: &Value, path: &str) -> Result<i64, ConfigError> {
    let Value::Number(n) = value else { return Err(bad(path, "a whole number")) };
    if let Some(i) = n.as_i64() {
        return Ok(i);
    }
    match n.as_f64() {
        Some(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e18 => Ok(f as i64),
        _ => Err(bad(path, "a whole number")),
    }
}

/// A whole number of at least 0.
pub fn parse_uint(value: &Value, path: &str) -> Result<u64, ConfigError> {
    u64::try_from(parse_int(value, path).map_err(|_| bad(path, "a whole number of at least 0"))?)
        .map_err(|_| bad(path, "a whole number of at least 0"))
}

/// A finite number.
pub fn parse_float(value: &Value, path: &str) -> Result<f64, ConfigError> {
    match value {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).ok_or_else(|| bad(path, "a number")),
        _ => Err(bad(path, "a number")),
    }
}

/// A string (a number or a boolean is refused: it must be quoted).
pub fn parse_string(value: &Value, path: &str) -> Result<String, ConfigError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        _ => Err(bad(path, "a string")),
    }
}

const NS: [(&str, u128); 8] = [
    ("ns", 1),
    ("us", 1_000),
    ("\u{b5}s", 1_000),
    ("\u{3bc}s", 1_000),
    ("ms", 1_000_000),
    ("s", 1_000_000_000),
    ("m", 60_000_000_000),
    ("h", 3_600_000_000_000),
];

/// Go's `time.ParseDuration`: a sign, then one or more numbers each with a
/// unit (`1h30m`, `1.5s`), or the single `0`. The result is in nanoseconds
/// and must fit a signed 64-bit count.
fn go_duration(text: &str) -> Option<i64> {
    let (negative, mut rest) = match text.as_bytes().first()? {
        b'-' => (true, text.get(1..)?),
        b'+' => (false, text.get(1..)?),
        _ => (false, text),
    };
    if rest == "0" {
        return Some(0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut total: u128 = 0;
    while !rest.is_empty() {
        let digits_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let (whole, tail) = rest.split_at(digits_end);
        let (fraction, tail) = match tail.strip_prefix('.') {
            Some(after) => {
                let end = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
                after.split_at(end)
            }
            None => ("", tail),
        };
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        let unit_end = tail.find(|c: char| c == '.' || c.is_ascii_digit()).unwrap_or(tail.len());
        let (unit, after) = tail.split_at(unit_end);
        let scale = NS.iter().find(|(name, _)| *name == unit)?.1;
        let whole_n: u128 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
        let mut value = whole_n.checked_mul(scale)?;
        // Digits past the nanosecond are dropped, as Go does.
        let mut place = scale;
        for digit in fraction.bytes() {
            place /= 10;
            value = value.checked_add(u128::from(digit - b'0') * place)?;
        }
        total = total.checked_add(value)?;
        if total > u128::from(i64::MAX.unsigned_abs()) + 1 {
            return None;
        }
        rest = after;
    }
    let signed = i128::try_from(total).ok()?;
    i64::try_from(if negative { -signed } else { signed }).ok()
}

/// MediaMTX's duration: a string in Go's units plus a day unit (`1d`,
/// `1d2h`, `-1d`); the empty string and `"0"` are zero; a bare number is
/// refused.
pub fn parse_duration(value: &Value, path: &str) -> Result<i64, ConfigError> {
    let expected = "a duration string such as 10s, 90m or 1d (a bare number is refused)";
    let Value::String(text) = value else { return Err(bad(path, expected)) };
    let digits = text.strip_prefix('-').unwrap_or(text);
    let days_end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    let (days, rest) = if days_end > 0 && digits.get(days_end..).is_some_and(|r| r.starts_with('d')) {
        let n: i128 = digits.get(..days_end).and_then(|d| d.parse().ok()).ok_or_else(|| bad(path, expected))?;
        (Some(n), digits.get(days_end + 1..).unwrap_or(""))
    } else {
        (None, text.as_str())
    };
    let non_days = if rest.is_empty() { 0 } else { i128::from(go_duration(rest).ok_or_else(|| bad(path, expected))?) };
    let Some(days) = days else { return i64::try_from(non_days).map_err(|_| bad(path, expected)) };
    let sum = non_days.checked_add(days.checked_mul(86_400_000_000_000).ok_or_else(|| bad(path, expected))?);
    let sum = sum.ok_or_else(|| bad(path, expected))?;
    i64::try_from(if text.starts_with('-') { -sum } else { sum }).map_err(|_| bad(path, expected))
}

/// MediaMTX's size (`bytefmt.ToBytes`): a non-negative decimal number
/// directly followed by `B`, `K`, `M`, `G`, `T`, `P` or `E` with an optional `B` or
/// `iB`, in any case; surrounding blanks are trimmed. A size past 2^63 is
/// refused (MediaMTX wraps it: D(D)).
pub fn parse_size(value: &Value, path: &str) -> Result<u64, ConfigError> {
    let expected = "a size such as 50M or 3GB (a number, then a unit)";
    let Value::String(text) = value else { return Err(bad(path, expected)) };
    let upper = text.trim().to_ascii_uppercase();
    let split = upper.find(|c: char| c.is_alphabetic()).ok_or_else(|| bad(path, expected))?;
    let (number, unit) = upper.split_at(split);
    let multiple: f64 = match unit {
        "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "P" | "PB" | "PIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "E" | "EB" | "EIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return Err(bad(path, expected)),
    };
    let well_formed = !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
        && number.bytes().any(|b| b.is_ascii_digit());
    let n: f64 = number.parse().ok().filter(|n: &f64| well_formed && *n >= 0.0).ok_or_else(|| bad(path, expected))?;
    let bytes = n * multiple;
    if bytes >= 9.2e18 {
        return Err(bad(path, "a size below 2^63 bytes"));
    }
    Ok(bytes as u64)
}

/// A list of a given item parser; a scalar is not a list (MediaMTX's JSON).
fn list<'a, T>(
    value: &'a Value,
    path: &str,
    expected: &str,
    max: usize,
    mut item: impl FnMut(&'a Value, &str) -> Result<T, ConfigError>,
) -> Result<Vec<T>, ConfigError> {
    let Value::Sequence(items) = value else { return Err(bad(path, expected)) };
    if items.len() > max {
        return Err(bad(path, &format!("at most {max} items")));
    }
    items.iter().enumerate().map(|(i, v)| item(v, &format!("{path}[{i}]"))).collect()
}

/// An IP address or a CIDR network, as `net.ParseCIDR` / `net.ParseIP` read one.
pub fn check_network(text: &str, path: &str) -> Result<(), ConfigError> {
    let expected = "an IP address or an IP/prefix network";
    let (address, prefix) = match text.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (text, None),
    };
    let ip: std::net::IpAddr = address.parse().map_err(|_| bad(path, expected))?;
    if let Some(prefix) = prefix {
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let digits = !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit());
        if !digits || prefix.parse::<u32>().map_or(true, |p| p > max) {
            return Err(bad(path, expected));
        }
    }
    Ok(())
}

/// MediaMTX's plain credential alphabet, the `sha256:` base64 form, or an
/// `argon2:` encoded hash (its structure only: the hash is never verified here).
pub fn check_credential(text: &str, path: &str) -> Result<(), ConfigError> {
    if text.is_empty() {
        return Ok(());
    }
    if let Some(hash) = text.strip_prefix("sha256:") {
        let ok = !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
        return if ok { Ok(()) } else { Err(bad(path, "a sha256 hash that is base64 encoded")) };
    }
    if let Some(hash) = text.strip_prefix("argon2:") {
        let parts: Vec<&str> = hash.split('$').collect();
        let ok = parts.first() == Some(&"")
            && matches!(parts.get(1), Some(&"argon2id" | &"argon2i" | &"argon2d"))
            && parts.len() >= 5
            && parts.get(parts.len() - 3).is_some_and(|p| p.starts_with("v=") || p.contains("m="))
            && parts.iter().skip(2).all(|p| !p.is_empty());
        return if ok { Ok(()) } else { Err(bad(path, "a valid argon2 hash")) };
    }
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"!$()*+.;<=>[]^_-{}@#&".contains(&b);
    if text.bytes().all(plain) {
        Ok(())
    } else {
        Err(bad(path, "a credential made of A-Z a-z 0-9 ! $ ( ) * + . ; < = > [ ] ^ _ - { } @ # &"))
    }
}

/// The codecs of an always-available track.
const TRACK_CODECS: [&str; 8] = ["AV1", "VP9", "H265", "H264", "MPEG4Audio", "Opus", "G711", "LPCM"];

/// One always-available track, with MediaMTX's per-codec rules.
fn track(value: &Value, path: &str) -> Result<Vec<(String, PathValue)>, ConfigError> {
    let Value::Mapping(map) = value else { return Err(bad(path, "a map (codec, sampleRate, channelCount, muLaw)")) };
    let (mut codec, mut rate, mut channels, mut mulaw) = (None, 0u64, 0u64, None);
    for (k, v) in map {
        let key = k.as_str().unwrap_or("");
        let at = format!("{path}.{key}");
        match key {
            "codec" => codec = Some(parse_string(v, &at)?),
            "sampleRate" => rate = parse_uint(v, &at)?,
            "channelCount" => channels = parse_uint(v, &at)?,
            "muLaw" => mulaw = Some(parse_bool(v, &at)?),
            _ => return Err(bad(path, "only the keys codec, sampleRate, channelCount and muLaw")),
        }
    }
    let codec = codec.unwrap_or_default();
    match codec.as_str() {
        c if ["AV1", "VP9", "H265", "H264", "Opus"].contains(&c) => {
            if rate != 0 || channels != 0 {
                return Err(bad(path, &format!("no sampleRate or channelCount for the codec '{codec}'")));
            }
        }
        "MPEG4Audio" | "G711" | "LPCM" => {
            let least = if codec == "MPEG4Audio" { 22050 } else { 8000 };
            if rate == 0 || channels == 0 {
                return Err(bad(path, &format!("sampleRate and channelCount for the codec '{codec}'")));
            }
            if rate < least {
                return Err(bad(path, &format!("a sampleRate of at least {least} for the codec '{codec}'")));
            }
        }
        _ => return Err(bad(path, &format!("a codec among {}", TRACK_CODECS.join(", ")))),
    }
    let mut out = vec![("codec".to_owned(), PathValue::Text(codec))];
    if rate != 0 {
        out.push(("sampleRate".to_owned(), PathValue::Int(i64::try_from(rate).unwrap_or(i64::MAX))));
        out.push(("channelCount".to_owned(), PathValue::Int(i64::try_from(channels).unwrap_or(i64::MAX))));
    }
    if let Some(m) = mulaw {
        out.push(("muLaw".to_owned(), PathValue::Bool(m)));
    }
    Ok(out)
}

/// One forward destination: `dest`, `destFingerprint`, `moqTransport`,
/// `whipBearerToken`. The rules on the destination itself are the entry's.
fn forward(value: &Value, path: &str) -> Result<Vec<(String, PathValue)>, ConfigError> {
    let Value::Mapping(map) = value else {
        return Err(bad(path, "a map (dest, destFingerprint, moqTransport, whipBearerToken)"));
    };
    let mut out = Vec::new();
    for (k, v) in map {
        let key = k.as_str().unwrap_or("");
        let at = format!("{path}.{key}");
        // An empty value (`destFingerprint:` with nothing after it, as the
        // documentation writes it) is the empty string, as Go reads it.
        let empty = Value::String(String::new());
        let v = if v.is_null() { &empty } else { v };
        let parsed = match key {
            "dest" => PathValue::Text(url_text(v, &at)?),
            "destFingerprint" => PathValue::Text(parse_string(v, &at)?),
            "whipBearerToken" => {
                let token = parse_string(v, &at)?;
                if token == REDACTED {
                    return Err(bad(&at, "a value other than the word reserved for redacted values"));
                }
                PathValue::Text(token)
            }
            "moqTransport" => PathValue::Text(parse_enum(v, &at, &["", "quic", "webtransport"])?),
            _ => return Err(bad(path, "only the keys dest, destFingerprint, moqTransport and whipBearerToken")),
        };
        if out.iter().any(|(existing, _): &(String, PathValue)| existing == key) {
            return Err(bad(path, "each key once"));
        }
        out.push((key.to_owned(), parsed));
    }
    Ok(out)
}

/// A string from a closed set.
pub fn parse_enum(value: &Value, path: &str, set: &[&str]) -> Result<String, ConfigError> {
    let text = parse_string(value, path)?;
    if set.contains(&text.as_str()) {
        return Ok(text);
    }
    let shown: Vec<&str> = set.iter().map(|s| if s.is_empty() { "\"\"" } else { s }).collect();
    Err(bad(path, &format!("one of {}", shown.join(", "))))
}

/// A URL that does not carry the word reserved for redacted values as its
/// user name, its password, or (`srt://`) its `passphrase` or `streamid`.
fn url_text(value: &Value, path: &str) -> Result<String, ConfigError> {
    let text = parse_string(value, path)?;
    let carries = if text.starts_with("srt://") {
        text.split(['?', '&']).any(|p| p == "passphrase=<redacted>" || p == "streamid=<redacted>")
    } else {
        let authority = text.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""));
        authority.rsplit_once('@').is_some_and(|(info, _)| {
            let (user, password) = info.split_once(':').unwrap_or((info, ""));
            user == REDACTED || password == REDACTED
        })
    };
    if carries {
        return Err(bad(path, "a URL without the word reserved for redacted values in it"));
    }
    Ok(text)
}

/// A string that is not the word reserved for redacted values.
fn secret_text(value: &Value, path: &str) -> Result<String, ConfigError> {
    let text = parse_string(value, path)?;
    if text == REDACTED {
        return Err(bad(path, "a value other than the word reserved for redacted values"));
    }
    Ok(text)
}

/// A value of the given kind, the key named by `path` in any error.
pub fn parse_value(kind: Kind, value: &Value, path: &str) -> Result<PathValue, ConfigError> {
    Ok(match kind {
        Kind::Bool => PathValue::Bool(parse_bool(value, path)?),
        Kind::Int => PathValue::Int(parse_int(value, path)?),
        Kind::Uint => {
            PathValue::Int(i64::try_from(parse_uint(value, path)?).map_err(|_| bad(path, "a smaller number"))?)
        }
        Kind::Float => PathValue::Float(parse_float(value, path)?.to_bits()),
        Kind::Text => PathValue::Text(parse_string(value, path)?),
        Kind::Secret => PathValue::Text(secret_text(value, path)?),
        Kind::Url => PathValue::Text(url_text(value, path)?),
        Kind::Duration => PathValue::Duration(parse_duration(value, path)?),
        Kind::Size => PathValue::Size(parse_size(value, path)?),
        Kind::Enum(set) => PathValue::Text(parse_enum(value, path, set)?),
        Kind::Credential => {
            let text = secret_text(value, path)?;
            check_credential(&text, path)?;
            PathValue::Text(text)
        }
        Kind::Networks => {
            PathValue::Strings(list(value, path, "a list of IP addresses or networks", MAX_LIST_ITEMS, |v, at| {
                let text = parse_string(v, at)?;
                check_network(&text, at)?;
                Ok(text)
            })?)
        }
        Kind::Uints => PathValue::Uints(list(value, path, "a list of whole numbers", 16, parse_uint)?),
        Kind::Floats => {
            PathValue::Floats(list(value, path, "a list of numbers", 16, |v, at| Ok(parse_float(v, at)?.to_bits()))?)
        }
        Kind::Strings => match value {
            Value::String(_) => PathValue::Strings(vec![parse_string(value, path)?]),
            _ => PathValue::Strings(list(value, path, "a string or a list of strings", MAX_SOURCES, parse_string)?),
        },
        Kind::Forward => PathValue::Records(list(value, path, "a list of destinations", MAX_FORWARDS, forward)?),
        Kind::Tracks => PathValue::Records(list(value, path, "a list of tracks", MAX_TRACKS, track)?),
    })
}
