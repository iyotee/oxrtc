//! A stream name as a part of a file name.
//!
//! A recordable stream name is 1 to 128 of `A-Z a-z 0-9 _ . -` (the core's plain
//! rule), so `.`,
//! `..`, `cam.`, `CON` and `Cam` beside `cam` are all legal names that a file
//! system reads as something else: this directory, the one above, `cam`, a
//! device, or one directory for two streams. None of them reaches the file
//! system as it is.
//!
//! A name is written as it is wherever it can be (MediaMTX's trees and ours
//! are then the same). Where the part of the path it makes would be one of
//! the above, it is written escaped: `~` in front, each of its trailing dots
//! as `~`. `~` is no character of a name, so an escaped form is no stream's
//! plain one: `CON` is `~CON`, `cam.` is `~cam~`, `..` is `~~~`.

/// Longest stream name, as the core's.
pub const MAX_NAME_LEN: usize = 128;

/// Longest part of a path (one directory or file name), in bytes: what every
/// common file system takes.
pub const MAX_COMPONENT_LEN: usize = 255;

/// What the file system a path is made for does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Device names, trailing dots and spaces, no case.
    Windows,
    /// No case (as macOS formats its disks by default).
    MacOs,
    /// Linux and the other Unixes: only `.` and `..` mean something else.
    Unix,
}

impl Platform {
    /// The platform this build runs on.
    pub const HOST: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Unix
    };

    /// Whether two names that differ only in case are one file here.
    pub fn folds_case(self) -> bool {
        matches!(self, Self::Windows | Self::MacOs)
    }

    /// Whether `component` (one directory or file name) would be read as
    /// something else than itself, or refused.
    pub fn misreads(self, component: &str) -> bool {
        matches!(component, "" | "." | "..")
            || (self == Self::Windows && (component.ends_with(['.', ' ']) || is_device_name(component)))
    }

    /// Whether `c` may stand in a directory or file name here.
    pub fn takes(self, c: char) -> bool {
        match c {
            '/' => false,
            '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' => self != Self::Windows,
            c => !c.is_control(),
        }
    }
}

/// Whether Windows opens a device when asked for the file `component`: `CON`,
/// `PRN`, `AUX`, `NUL`, `COM0` to `COM9`, `LPT0` to `LPT9`, in any case, with
/// or without an extension.
pub fn is_device_name(component: &str) -> bool {
    let stem = component.split_once('.').map_or(component, |(stem, _)| stem).trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL"].iter().any(|device| stem.eq_ignore_ascii_case(device)) {
        return true;
    }
    match stem.as_bytes().split_last() {
        Some((digit, port)) => {
            digit.is_ascii_digit() && (port.eq_ignore_ascii_case(b"COM") || port.eq_ignore_ascii_case(b"LPT"))
        }
        None => false,
    }
}

/// Whether `name` is a stream name a recording tree takes: the plain rule of
/// `oxrtc_core::paths::is_plain_name` (a test holds the two together). The
/// hub's own rule is wider (`a/b`, `a b`, `ü`): a stream it accepts may not be
/// recordable, and the recorder says so at its own boundary.
pub fn is_stream_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Whether `name` has an escaped form: whether some platform could read a part
/// of a path made of it as something else.
pub(crate) fn escapable(name: &str) -> bool {
    matches!(name, "." | "..") || name.ends_with('.') || is_device_name(name)
}

/// The escaped form of a stream name.
pub(crate) fn escape(name: &str) -> String {
    let kept = name.trim_end_matches('.');
    let mut out = String::with_capacity(name.len() + 1);
    out.push('~');
    out.push_str(kept);
    out.extend(std::iter::repeat_n('~', name.len() - kept.len()));
    out
}

/// The stream name a part of a path stands for: itself, or what its escaped
/// form says. `None` when it is neither, so that `~cam` and `cam` are never
/// two files of one stream.
pub(crate) fn unescape(written: &str) -> Option<String> {
    let Some(rest) = written.strip_prefix('~') else {
        return is_stream_name(written).then(|| written.to_owned());
    };
    let kept = rest.trim_end_matches('~');
    let mut name = String::with_capacity(rest.len());
    name.push_str(kept);
    name.extend(std::iter::repeat_n('.', rest.len() - kept.len()));
    (is_stream_name(&name) && escapable(&name)).then_some(name)
}

/// The first two names of `names` that are one file on `platform` though they
/// are two streams, for the configuration to refuse. Names equal byte for byte
/// are one stream.
pub fn case_clash<'a>(names: impl IntoIterator<Item = &'a str>, platform: Platform) -> Option<(&'a str, &'a str)> {
    if !platform.folds_case() {
        return None;
    }
    let mut seen = std::collections::BTreeMap::new();
    for name in names {
        match seen.insert(name.to_ascii_lowercase(), name) {
            Some(other) if other != name => return Some((other, name)),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[path = "name_tests.rs"]
mod tests;
