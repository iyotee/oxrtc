//! The rules MediaMTX 1.21.3 applies when it validates a path
//! (`internal/conf/path.go` `validate`), over the merged settings of each
//! entry: the words are MediaMTX's where the rule is the same (plan
//! N-PATHS-REGEX, M2), and never carry a value.
//!
//! What needs another part of the build is not here: whether a regular
//! expression compiles is the core's table (PF2), the Raspberry Pi value sets
//! and the file of `alwaysAvailableFile` are the families' own (PF3).

use super::ConfigError;
use super::paths::{NameKind, PathPartial, PathsSection, check_path_name, effective, name_kind};
use super::paths_value::PathValue;

fn refuse(message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(message.into())
}

fn flag(defaults: &PathPartial, entry: &PathPartial, key: &str) -> bool {
    effective(defaults, entry, key).as_bool().unwrap_or(false)
}

fn text(defaults: &PathPartial, entry: &PathPartial, key: &str) -> String {
    match effective(defaults, entry, key) {
        PathValue::Text(s) => s,
        _ => String::new(),
    }
}

fn nanos(defaults: &PathPartial, entry: &PathPartial, key: &str) -> i64 {
    effective(defaults, entry, key).as_duration().unwrap_or(0)
}

/// The parts of a source URL MediaMTX's `validateURL` looks at.
struct Parts<'a> {
    scheme: &'a str,
    host_port: &'a str,
}

/// MediaMTX's `validateURL`: `$G1` is replaced by a placeholder first (a port
/// by `1935`), then the URL must have a scheme and a host, and a user name
/// needs its password (an empty one is written `user:@host`).
fn url_parts(source: &str) -> Result<Parts<'_>, String> {
    let not_valid = || "is not a valid URL".to_owned();
    if source.chars().any(|c| c.is_control()) {
        return Err(not_valid());
    }
    let (scheme, rest) = source.split_once("://").ok_or_else(not_valid)?;
    let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok {
        return Err(not_valid());
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest.get(..end).unwrap_or("");
    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    if host_port.is_empty() || host_port.contains([' ', '\\']) {
        return Err(not_valid());
    }
    // A port that is not a number is not a URL (Go: "invalid port").
    let port = match host_port.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map(|(_, after)| after).ok_or_else(not_valid)?,
        None => host_port.rfind(':').and_then(|i| host_port.get(i..)).unwrap_or(""),
    };
    if let Some(digits) = port.strip_prefix(':') {
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(not_valid());
        }
    } else if !port.is_empty() {
        return Err(not_valid());
    }
    if let Some(info) = userinfo {
        let (user, password) = match info.split_once(':') {
            Some((u, p)) => (u, Some(p)),
            None => (info, None),
        };
        match (user.is_empty(), password) {
            (false, None) => {
                return Err("username was provided but password is missing; if the password is intentionally empty, use 'user:@host'".to_owned());
            }
            (true, Some(p)) if !p.is_empty() => return Err("password was provided but username is missing".to_owned()),
            _ => {}
        }
    }
    Ok(Parts { scheme, host_port })
}

/// `$G1` stands for a name's capture: a placeholder for the check.
fn with_placeholders(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("$G") {
        out.push_str(rest.get(..at).unwrap_or(""));
        let after = rest.get(at + 2..).unwrap_or("");
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            out.push_str("$G");
            rest = after;
            continue;
        }
        out.push_str(if out.ends_with(':') { "1935" } else { "abc" });
        rest = after.get(digits..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

fn valid_url(source: &str, field: &str) -> Result<(), ConfigError> {
    let replaced = with_placeholders(source);
    url_parts(&replaced).map(|_| ()).map_err(|why| refuse(format!("'{field}' {why}")))
}

fn has_port(source: &str, field: &str) -> Result<(), ConfigError> {
    let replaced = with_placeholders(source);
    let parts = url_parts(&replaced).map_err(|why| refuse(format!("'{field}' {why}")))?;
    let (_, port) = parts.host_port.rsplit_once(':').unwrap_or(("", ""));
    if port.is_empty() || parts.host_port.ends_with(']') {
        return Err(refuse(format!("'{field}' is missing the port")));
    }
    Ok(())
}

/// A redirect target: `/name` or an RTSP URL.
fn check_redirect(field: &str, target: &str) -> Result<(), ConfigError> {
    match target.strip_prefix('/') {
        Some(name) => {
            check_path_name(name).map_err(|rule| refuse(format!("'{field}': {rule}")))?;
        }
        None => {
            let ok = ["rtsp://", "rtsps://"].iter().any(|s| target.starts_with(s)) && url_parts(target).is_ok();
            if !ok {
                return Err(refuse(format!("'{field}' is not a valid RTSP URL")));
            }
        }
    }
    Ok(())
}

fn check_passphrase(field: &str, value: &str) -> Result<(), ConfigError> {
    if value.is_empty() || (10..=79).contains(&value.len()) {
        return Ok(());
    }
    Err(refuse(format!("invalid '{field}': must be between 10 and 79 characters")))
}

const FORWARD_SCHEMES: [&str; 8] = ["rtmp", "rtmps", "rtsp", "rtsps", "srt", "moqt", "whip", "whips"];

fn check_forward(entry: &[(String, PathValue)], at: usize) -> Result<(), ConfigError> {
    let dest = entry.iter().find(|(k, _)| k == "dest").and_then(|(_, v)| v.as_text()).unwrap_or("");
    let fail = |why: String| refuse(format!("invalid 'forward': entry {at}: {why}"));
    if dest.is_empty() {
        return Err(fail("destination is empty".into()));
    }
    let replaced = with_placeholders(&dest.replace("$MTX_PATH", "path"));
    let parts = url_parts(&replaced).map_err(|why| fail(format!("'dest' {why}")))?;
    if !FORWARD_SCHEMES.contains(&parts.scheme) {
        return Err(fail(format!(
            "unsupported scheme '{}', supported ones are rtmp, rtmps, rtsp, rtsps, srt, moqt, whip and whips",
            parts.scheme
        )));
    }
    Ok(())
}

/// The prefixes of a static source and whether the source needs a port or an SDP.
fn check_source(source: &str, defaults: &PathPartial, entry: &PathPartial) -> Result<(), ConfigError> {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| source.starts_with(p));
    match source {
        "publisher" => check_passphrase("srtPublishPassphrase", &text(defaults, entry, "srtPublishPassphrase")),
        "redirect" => {
            let target = text(defaults, entry, "sourceRedirect");
            if target.is_empty() {
                return Err(refuse("source redirect must be filled"));
            }
            check_redirect("sourceRedirect", &target)
        }
        "rpiCamera" => Ok(()),
        _ if starts(&["rtsp://", "rtsps://", "rtsp+http://", "rtsps+http://", "rtsp+ws://", "rtsps+ws://"]) => {
            valid_url(source, "source")
        }
        _ if starts(&["rtmp://", "rtmps://", "http://", "https://", "srt://", "moqt://", "whep://", "wheps://"]) => {
            valid_url(source, "source")
        }
        _ if starts(&["udp://", "udp+mpegts://"]) => has_port(source, "source"),
        _ if starts(&["udp+rtp://"]) => {
            has_port(source, "source")?;
            sdp_given(defaults, entry)
        }
        _ if starts(&["unix+mpegts://"]) => Ok(()),
        _ if starts(&["unix+rtp://"]) => sdp_given(defaults, entry),
        _ => Err(refuse("invalid source: not one of publisher, redirect, rpiCamera or a URL of a supported scheme")),
    }
}

fn sdp_given(defaults: &PathPartial, entry: &PathPartial) -> Result<(), ConfigError> {
    if text(defaults, entry, "rtpSDP").is_empty() { Err(refuse("`rtpSDP` was not provided")) } else { Ok(()) }
}

const DAY_NANOS: i64 = 86_400_000_000_000;

/// One entry, as MediaMTX's `validate` reads it.
fn check_entry(name: &str, defaults: &PathPartial, entry: &PathPartial) -> Result<(), ConfigError> {
    let pattern = name_kind(name) != NameKind::Plain;
    let source = text(defaults, entry, "source");
    let own_sources = matches!(effective(defaults, entry, "sources"), PathValue::Strings(v) if !v.is_empty());
    if own_sources && entry.get("source").is_some() {
        return Err(refuse("'source' and 'sources' cannot be used together"));
    }
    let publisher = source == "publisher" && !own_sources;
    if !text(defaults, entry, "srtPublishPassphrase").is_empty() && !publisher {
        return Err(refuse("'srtPublishPassphase' can only be used when source is 'publisher'"));
    }
    if source != "redirect" && !text(defaults, entry, "sourceRedirect").is_empty() {
        return Err(refuse("'sourceRedirect' is useless when source is not 'redirect'"));
    }
    if !own_sources {
        check_source(&source, defaults, entry)?;
    }
    let on_demand = flag(defaults, entry, "sourceOnDemand");
    let static_source = !publisher && source != "redirect";
    if on_demand {
        if publisher {
            return Err(refuse("'sourceOnDemand' is useless when source is 'publisher'"));
        }
    } else if static_source && pattern {
        return Err(refuse(
            "a path with a regular expression (or path 'all_others') and a static source must have 'sourceOnDemand' set to true",
        ));
    }
    check_passphrase("readRTPassphrase", &text(defaults, entry, "srtReadPassphrase"))?;
    if let PathValue::Records(items) = effective(defaults, entry, "forward") {
        for (i, item) in items.iter().enumerate() {
            check_forward(item, i)?;
        }
    }
    let fallback = text(defaults, entry, "fallback");
    if !fallback.is_empty() {
        check_redirect("fallback", &fallback)?;
    }
    check_always_available(pattern, on_demand, defaults, entry)?;
    check_record(defaults, entry)?;
    check_hooks(pattern, &source, defaults, entry)
}

fn check_always_available(
    pattern: bool,
    on_demand: bool,
    defaults: &PathPartial,
    entry: &PathPartial,
) -> Result<(), ConfigError> {
    if !flag(defaults, entry, "alwaysAvailable") {
        return Ok(());
    }
    if pattern {
        return Err(refuse(
            "'alwaysAvailable' cannot be used in a path with a regular expression (or path 'all_others')",
        ));
    }
    if on_demand {
        return Err(refuse("'sourceOnDemand' is not compatible with 'alwaysAvailable'"));
    }
    if !text(defaults, entry, "runOnDemand").is_empty() || !text(defaults, entry, "runOnUnDemand").is_empty() {
        return Err(refuse("'runOnDemand' and 'runOnUnDemand' cannot be used with 'alwaysAvailable'"));
    }
    let tracks = matches!(effective(defaults, entry, "alwaysAvailableTracks"), PathValue::Records(t) if !t.is_empty());
    if !text(defaults, entry, "alwaysAvailableFile").is_empty() {
        if tracks {
            return Err(refuse("'alwaysAvailableFile' and 'alwaysAvailableTracks' cannot be used together"));
        }
    } else if !tracks {
        return Err(refuse("'alwaysAvailableTracks' must contain at least one track"));
    }
    if flag(defaults, entry, "useAbsoluteTimestamp") {
        return Err(refuse("'useAbsoluteTimestamp' cannot be used with 'alwaysAvailable'"));
    }
    Ok(())
}

fn check_record(defaults: &PathPartial, entry: &PathPartial) -> Result<(), ConfigError> {
    let path = text(defaults, entry, "recordPath");
    if !path.contains("%path") {
        return Err(refuse("'recordPath' must contain %path"));
    }
    if !path.contains("%s") && !["%Y", "%m", "%d", "%H", "%M", "%S"].iter().all(|f| path.contains(f)) {
        return Err(refuse("'recordPath' must contain either %s or %Y %m %d %H %M %S"));
    }
    let segment = nanos(defaults, entry, "recordSegmentDuration");
    if segment > DAY_NANOS {
        return Err(refuse("maximum segment duration is 1 day"));
    }
    let delete_after = nanos(defaults, entry, "recordDeleteAfter");
    if delete_after != 0 && delete_after < segment {
        return Err(refuse("'recordDeleteAfter' cannot be lower than 'recordSegmentDuration'"));
    }
    Ok(())
}

fn check_hooks(pattern: bool, source: &str, defaults: &PathPartial, entry: &PathPartial) -> Result<(), ConfigError> {
    if !text(defaults, entry, "runOnInit").is_empty() && pattern {
        return Err(refuse(
            "a path with a regular expression (or path 'all_others') does not support option 'runOnInit'; use another path",
        ));
    }
    let on_demand_hook =
        !text(defaults, entry, "runOnDemand").is_empty() || !text(defaults, entry, "runOnUnDemand").is_empty();
    if on_demand_hook && source != "publisher" {
        return Err(refuse("'runOnDemand' and 'runOnUnDemand' can be used only when source is 'publisher'"));
    }
    Ok(())
}

/// Every entry against MediaMTX's rules, in the byte order of the names (the
/// first refusal is the one MediaMTX reports).
pub fn check(section: &PathsSection) -> Result<(), ConfigError> {
    let mut sorted: Vec<&(String, PathPartial)> = section.entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, entry) in sorted {
        check_entry(name, &section.defaults, entry)?;
    }
    Ok(())
}
