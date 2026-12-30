//! The harness of the capability readers, for the fuzz target `ffmpeg_caps`
//! (`fuzz/`) and the property tests: whatever the program called FFmpeg
//! prints, nothing here panics, the answer is the same twice, every name is a
//! short word of the text and the sets are bounded.

use std::collections::BTreeSet;

use super::parse::{self, MAX_NAME, MAX_NAMES};
use super::{Caps, Listings, needed_encoders};

/// The first byte says which of the eight listings the rest is given as (all of
/// them when it is 8 or more); the rest is the text, read as lossy UTF-8.
///
/// # Errors
///
/// The invariant that broke.
pub(crate) fn listing_bytes(data: &[u8]) -> Result<(), String> {
    let Some((which, rest)) = data.split_first() else { return Ok(()) };
    let text = String::from_utf8_lossy(rest).into_owned();
    let words: BTreeSet<&str> = text.split(|c: char| c.is_whitespace() || c == ',').collect();
    let named = |set: &BTreeSet<String>, what: &str| -> Result<(), String> {
        if set.len() > MAX_NAMES {
            return Err(format!("{} {what}", set.len()));
        }
        for name in set {
            if name.is_empty() || name.len() > MAX_NAME || !words.contains(name.as_str()) {
                return Err(format!("{what}: {name:?} is not a short word of the text"));
            }
        }
        Ok(())
    };

    let caps = Caps::from_listings(&all_as(&text, *which));
    if caps != Caps::from_listings(&all_as(&text, *which)) {
        return Err("two answers for the same text".into());
    }
    for (set, what) in [
        (&caps.filters, "filters"),
        (&caps.hwaccels, "hwaccels"),
        (&caps.indevs, "devices"),
        (&caps.protocols, "protocols"),
        (&caps.output_protocols, "output protocols"),
        (&caps.encoders, "encoders"),
        (&caps.decoders, "decoders"),
    ] {
        named(set, what)?;
    }
    if caps.libavformat.is_some() && !text.contains("libavformat") {
        return Err("a libavformat version from a text that does not say it".into());
    }
    if let Some(release) = &caps.version
        && (release.len() > MAX_NAME || !release.chars().all(|c| c.is_ascii_graphic()))
    {
        return Err(format!("the release {release:?}"));
    }
    // The sum of the lines: a listing is the union of what each line says.
    let by_line: BTreeSet<String> = text.lines().flat_map(parse::filters).collect();
    if by_line != parse::filters(&text) {
        return Err("the filter listing is not the sum of its lines".into());
    }
    check_arguments(&caps, &text)
}

/// The text as the listing `which` selects, or as all eight.
fn all_as(text: &str, which: u8) -> Listings {
    let some = || Some(text.to_owned());
    match which {
        0 => Listings { version: some(), ..Listings::default() },
        1 => Listings { encoders: some(), ..Listings::default() },
        2 => Listings { decoders: some(), ..Listings::default() },
        3 => Listings { filters: some(), ..Listings::default() },
        4 => Listings { hwaccels: some(), ..Listings::default() },
        5 => Listings { devices: some(), ..Listings::default() },
        6 => Listings { protocols: some(), ..Listings::default() },
        7 => Listings { hls: some(), ..Listings::default() },
        _ => Listings {
            version: some(),
            encoders: some(),
            decoders: some(),
            filters: some(),
            hwaccels: some(),
            devices: some(),
            protocols: some(),
            hls: some(),
        },
    }
}

/// The words of the text as an argument vector: the encoders asked for are
/// words of it, the burst flags are added only before a `-re`, once.
fn check_arguments(caps: &Caps, text: &str) -> Result<(), String> {
    let args: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    for name in needed_encoders(&args) {
        if !args.iter().any(|arg| arg == name) {
            return Err(format!("the encoder {name:?} is not an argument"));
        }
    }
    let paced = {
        let mut paced = args.clone();
        caps.pace_inputs(&mut paced);
        paced
    };
    let burst = paced.len() - args.len();
    if burst != 0 && burst != 2 {
        return Err(format!("{burst} arguments added"));
    }
    if burst == 2
        && !paced.windows(3).any(|w| matches!(w, [burst, _, re] if burst == "-readrate_initial_burst" && re == "-re"))
    {
        return Err("the burst flag is not in front of -re".into());
    }
    let mut twice = paced.clone();
    caps.pace_inputs(&mut twice);
    if twice != paced {
        return Err("the burst flag added twice".into());
    }
    // A listing that names no encoder refuses nothing.
    if caps.encoders.is_empty() && caps.missing_encoder(&args).is_some() {
        return Err("an encoder refused with no listing read".into());
    }
    Ok(())
}
