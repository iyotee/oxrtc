//! Which profile of the camera is the source (`OVB3`).
//!
//! go2rtc leaves the choice to the user's token or index (its README:
//! `subtype=MediaProfile00001`, index 0 by default). oxrtc reads those the
//! same way and adds a choice by what the profiles are: `#profile=main`,
//! `sub`, `best`, `lowest`, `h264`, `h265`, `mjpeg`, from the typed profile
//! of `OVA3` (Media2 when the camera has it, so that an H.265 profile is
//! seen), and `#profiles=all` for a stream that holds every profile.
//!
//! A choice by kind gives a ranked list, not one profile: some cameras
//! refuse `GetStreamUri` for a profile (one with no audio, one a PTZ preset
//! owns), and the resolver goes on to the next candidate. A token or an
//! index names exactly one profile and gives a list of one: asking for it
//! and getting another would be a lie.
//!
//! The order is the camera's. A token chosen by the user is kept across runs
//! whatever order the camera lists its profiles in on the next call; an
//! index is the camera's order at the moment of the call, as in go2rtc.
//! What a camera wrote (tokens) is quoted in the errors here only after
//! [`show`] has taken from it everything but printable ASCII.

use std::cmp::Reverse;

use oxrtc_core::{SourceError, SourceSpec};
use oxrtc_onvif::encoder::VideoEncoding;
use oxrtc_onvif::profile::Profile;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::spec::{OnvifTarget, ProfileKind, Selector};

/// The most profiles `#profiles=all` makes sources of.
pub const MAX_EXPANDED: usize = 32;

/// How many tokens an error lists.
const SHOWN_TOKENS: usize = 8;

/// What the profile is for: the stream wants a video encoder, the still a
/// video to take a picture of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// `GetStreamUri`.
    Stream,
    /// `GetSnapshotUri`.
    Snapshot,
}

/// Whether `profile` can be asked for the address `need` names.
#[must_use]
pub fn usable(profile: &Profile, need: Need) -> bool {
    match need {
        Need::Stream => profile.has_video(),
        Need::Snapshot => profile.has_video() || profile.video_source.is_some(),
    }
}

/// The picture area, in pixels: the encoder's, else the source's bounds.
fn area(profile: &Profile) -> u64 {
    let encoded = profile.video_encoder.as_ref().map_or(0, |e| u64::from(e.width) * u64::from(e.height));
    if encoded > 0 {
        return encoded;
    }
    profile.video_source.as_ref().and_then(|s| s.bounds).map_or(0, |b| u64::from(b.width) * u64::from(b.height))
}

fn bitrate(profile: &Profile) -> u32 {
    profile.video_encoder.as_ref().and_then(|e| e.bitrate).unwrap_or(0)
}

fn encoding(profile: &Profile) -> Option<&VideoEncoding> {
    profile.video_encoder.as_ref().map(|e| &e.encoding)
}

fn is_h265(profile: &Profile) -> bool {
    encoding(profile) == Some(&VideoEncoding::H265)
}

/// Text a camera chose, fit to put in a message: printable ASCII only, cut.
#[must_use]
pub fn show(text: &str) -> String {
    let mut out: String = text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(64).collect();
    if text.chars().count() > 64 {
        out.push_str("...");
    }
    out
}

fn tokens_of(profiles: &[Profile]) -> String {
    let mut listed: Vec<String> = profiles.iter().take(SHOWN_TOKENS).map(|p| show(&p.token)).collect();
    if profiles.len() > SHOWN_TOKENS {
        listed.push(format!("and {} more", profiles.len() - SHOWN_TOKENS));
    }
    listed.join(", ")
}

fn declined(why: String) -> SourceError {
    SourceError::Declined(why)
}

/// The profiles to try, best first, for `selector`.
///
/// # Errors
/// [`SourceError::Declined`] when the camera has no profile that fits, with
/// what it has (its tokens, cleaned) so that the user can write one.
pub fn candidates<'a>(
    profiles: &'a [Profile],
    selector: &Selector,
    need: Need,
) -> Result<Vec<&'a Profile>, SourceError> {
    if profiles.is_empty() {
        return Err(declined("the camera lists no media profile".into()));
    }
    let usable_ones = || profiles.iter().filter(|p| usable(p, need));
    let found: Vec<&Profile> = match selector {
        Selector::First => usable_ones().collect(),
        Selector::Index(n) => {
            let profile = profiles.get(*n).ok_or_else(|| {
                declined(format!("the camera has {} profile(s) and the source asks for number {n}", profiles.len()))
            })?;
            if !usable(profile, need) {
                return Err(declined(format!("profile {n} ({}) has no video to play", show(&profile.token))));
            }
            vec![profile]
        }
        Selector::Token(token) => {
            let profile = profiles.iter().find(|p| p.token == *token).ok_or_else(|| {
                declined(format!("the camera has no profile with that token; it lists: {}", tokens_of(profiles)))
            })?;
            if !usable(profile, need) {
                return Err(declined(format!("profile {} has no video to play", show(&profile.token))));
            }
            vec![profile]
        }
        Selector::Kind(kind) => ranked(usable_ones().collect(), *kind),
    };
    if found.is_empty() {
        return Err(declined(match selector {
            Selector::Kind(kind) => {
                format!("none of the camera's profiles is {}; it lists: {}", kind_name(*kind), tokens_of(profiles))
            }
            _ => format!("none of the camera's profiles has a video; it lists: {}", tokens_of(profiles)),
        }));
    }
    Ok(found)
}

fn kind_name(kind: ProfileKind) -> &'static str {
    match kind {
        ProfileKind::Main => "a main stream",
        ProfileKind::Sub => "a sub stream",
        ProfileKind::Best => "the best stream",
        ProfileKind::Lowest => "the lowest stream",
        ProfileKind::H264 => "H.264",
        ProfileKind::H265 => "H.265",
        ProfileKind::Mjpeg => "Motion JPEG",
    }
}

/// Orders `pool` for `kind`. Every sort is stable, so a tie keeps the camera's order.
fn ranked(mut pool: Vec<&Profile>, kind: ProfileKind) -> Vec<&Profile> {
    // A browser plays H.264 and MJPEG without a transcode: `main` and `sub`
    // put them first and keep H.265 as the last resort, `best` does not.
    let browser_first = |a: &&Profile| u8::from(is_h265(a));
    match kind {
        ProfileKind::Main => {
            pool.sort_by_key(|p| (browser_first(p), Reverse(area(p)), Reverse(bitrate(p))));
        }
        ProfileKind::Best => {
            pool.sort_by_key(|p| (Reverse(area(p)), Reverse(bitrate(p))));
        }
        ProfileKind::Sub => {
            // A size the camera did not give is not "the smallest": it goes last.
            pool.sort_by_key(|p| (browser_first(p), area(p) == 0, area(p), bitrate(p)));
        }
        ProfileKind::Lowest => {
            pool.sort_by_key(|p| (area(p) == 0, area(p), bitrate(p)));
        }
        ProfileKind::H264 | ProfileKind::H265 | ProfileKind::Mjpeg => {
            let wanted = match kind {
                ProfileKind::H264 => VideoEncoding::H264,
                ProfileKind::H265 => VideoEncoding::H265,
                _ => VideoEncoding::Jpeg,
            };
            pool.retain(|p| encoding(p) == Some(&wanted));
            pool.sort_by_key(|p| (Reverse(area(p)), Reverse(bitrate(p))));
        }
    }
    pool
}

/// Every profile with something to play, in the camera's order (`#profiles=all`).
#[must_use]
pub fn all(profiles: &[Profile], need: Need) -> Vec<&Profile> {
    profiles.iter().filter(|p| usable(p, need)).take(MAX_EXPANDED).collect()
}

/// The sources a `#profiles=all` source stands for: the same text with
/// `#profiles=all` replaced by `#token=<token>` of each profile in turn, which
/// reads as a token whatever it looks like (a camera whose tokens are `1`
/// and `2` is not asking for the profiles at those indexes).
///
/// # Errors
/// [`SourceError::Protocol`] when `spec` is not an `onvif://` source or does
/// not say `#profiles=all`; [`SourceError::Declined`] when the camera has no
/// profile to play.
pub fn expand(spec: &SourceSpec, profiles: &[Profile]) -> Result<Vec<SourceSpec>, SourceError> {
    let target = OnvifTarget::parse(spec).map_err(|e| SourceError::Protocol(e.to_string()))?;
    if !target.all_profiles {
        return Err(SourceError::Protocol("the source does not say #profiles=all".into()));
    }
    let need = if target.snapshot { Need::Snapshot } else { Need::Stream };
    let chosen = all(profiles, need);
    if chosen.is_empty() {
        return Err(declined(format!("none of the camera's profiles has a video; it lists: {}", tokens_of(profiles))));
    }
    chosen
        .into_iter()
        .map(|profile| {
            let mut text = spec.base().to_owned();
            for (key, value) in spec.fragments().filter(|(key, _)| *key != "profiles") {
                text.push('#');
                text.push_str(key);
                if !value.is_empty() {
                    text.push('=');
                    text.push_str(value);
                }
            }
            text.push_str("#token=");
            text.push_str(&utf8_percent_encode(&profile.token, NON_ALPHANUMERIC).to_string());
            SourceSpec::parse(&text)
                .map_err(|_| SourceError::Protocol("a profile token that makes no usable source".into()))
        })
        .collect()
}

#[cfg(test)]
#[path = "choose_tests.rs"]
mod tests;
