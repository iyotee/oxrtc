//! The readers of what `ffmpeg -version`, `-decoders`, `-filters`, `-hwaccels`,
//! `-devices` and `-protocols` print (`-encoders` is read by
//! [`crate::hardware::run::parse_encoders`], which the hardware probe already
//! had). FFmpeg is the operator's program and what it prints is read, never
//! trusted: every reader takes any text, never panics, keeps at most
//! [`MAX_NAMES`] names of at most [`MAX_NAME`] bytes, and a name is made of
//! letters, digits and `_ + - .` only (it reaches the log and, later, the API).

use std::collections::BTreeSet;

/// Most names kept from one listing (FFmpeg 8.0 has about 600 encoders and 450
/// filters).
pub(crate) const MAX_NAMES: usize = 4096;

/// Longest name kept.
pub(crate) const MAX_NAME: usize = 64;

/// Whether the option listing of the HLS demuxer (`-h demuxer=hls`) has
/// `option`; `None` when the text is not that listing (an FFmpeg built without
/// the demuxer says `Unknown format`).
pub(crate) fn hls_option(text: &str, option: &str) -> Option<bool> {
    let listed = |name: &str| text.lines().any(|line| line.split_whitespace().next() == Some(name));
    listed("-live_start_index").then(|| listed(option))
}

/// A name FFmpeg could have written.
fn is_name(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= MAX_NAME
        && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '.'))
}

/// Adds `word` when it is a name and there is still room.
fn keep(names: &mut BTreeSet<String>, word: &str) {
    if names.len() < MAX_NAMES && is_name(word) {
        names.insert(word.to_owned());
    }
}

/// The names of `set` that this module would have kept, at most [`MAX_NAMES`]
/// (the encoder reader the hardware probe wrote keeps any word).
pub(crate) fn bounded(set: BTreeSet<String>) -> BTreeSet<String> {
    set.into_iter().filter(|name| is_name(name)).take(MAX_NAMES).collect()
}

/// The release in the first line (`ffmpeg version 8.0.1-essentials_build-www.gyan.dev
/// Copyright ...`): its first word, kept to 64 bytes of printable characters.
pub(crate) fn release(text: &str) -> Option<String> {
    let line = text.lines().find(|line| line.trim_start().starts_with("ffmpeg version "))?;
    let word = line.trim_start().strip_prefix("ffmpeg version ")?.split_whitespace().next()?;
    let shown: String = word.chars().filter(|c| c.is_ascii_graphic()).take(MAX_NAME).collect();
    (!shown.is_empty()).then_some(shown)
}

/// The major number of a release word: `8.0.1-full_build` is 8, `n7.1` is 7, a
/// build from FFmpeg's development branch (`N-121000-g...`) is newer than every
/// release.
pub(crate) fn major(release: &str) -> Option<u32> {
    if release.starts_with("N-") {
        return Some(u32::MAX);
    }
    let digits: String = release.trim_start_matches('n').chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `libavformat    62.  3.100 / 62.  3.100` is `(62, 3)`.
pub(crate) fn libavformat(text: &str) -> Option<(u32, u32)> {
    let line = text.lines().find(|line| line.trim_start().starts_with("libavformat"))?;
    let numbers = line.trim_start().strip_prefix("libavformat")?.split('/').next()?;
    let compact: String = numbers.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parts = compact.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// The filters of `ffmpeg -filters`: two flag characters (timeline, slice
/// threading; FFmpeg 6.1 and 7.1 add a third, command support), or dots, the
/// name, then the pads (`V->V`, `|->V`, `N->N`) and the description.
pub(crate) fn filters(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(flags), Some(name), Some(pads)) = (words.next(), words.next(), words.next()) else { continue };
        let flagged = (2..=3).contains(&flags.len()) && flags.chars().all(|c| matches!(c, 'T' | 'S' | 'C' | '.'));
        if flagged && pads.contains("->") {
            keep(&mut names, name);
        }
    }
    names
}

/// The methods under `Hardware acceleration methods:`, one a line.
pub(crate) fn hwaccels(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with(':') {
            inside = trimmed.starts_with("Hardware acceleration");
        } else if inside {
            keep(&mut names, trimmed);
        }
    }
    names
}

/// The input devices of `ffmpeg -devices`: after the legend, a flag column
/// (`D` demuxing, `E` muxing, both for a device that does both), the name or
/// names (`video4linux2,v4l2`) and a description. Only those that demux are
/// inputs.
pub(crate) fn input_devices(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(flags), Some(listed)) = (words.next(), words.next()) else { continue };
        if matches!(flags, "D" | "DE") && listed != "=" {
            for name in listed.split(',') {
                keep(&mut names, name);
            }
        }
    }
    names
}

/// The input and the output protocols of `ffmpeg -protocols`, in that order:
/// two lists, each under its `Input:` or `Output:` line.
pub(crate) fn protocols(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut input, mut output) = (BTreeSet::new(), BTreeSet::new());
    let mut inside = None;
    for line in text.lines() {
        match line.trim() {
            "Input:" => inside = Some(true),
            "Output:" => inside = Some(false),
            word => match inside {
                Some(true) => keep(&mut input, word),
                Some(false) => keep(&mut output, word),
                None => {}
            },
        }
    }
    (input, output)
}
