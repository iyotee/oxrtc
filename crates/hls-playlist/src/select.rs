//! Which variant, and which audio rendition, an HLS source reads. Pure: no
//! I/O, no clock, the same master and the same options give the same answer
//! whatever order equal variants are listed in.

use std::cmp::Reverse;

use crate::codecs::{Class, Family, Support, codec_support, parse_codecs};
use crate::master::{Master, RenditionType, Variant};
use crate::text;

/// `#bandwidth=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandwidthPref {
    /// The highest.
    Max,
    /// The lowest.
    Min,
    /// The highest not above this many bits a second (the lowest when all are).
    AtMost(u64),
}

/// `#video=`: a family to prefer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoPref {
    /// H.264.
    H264,
    /// H.265.
    H265,
}

/// The per-stream options that steer the choice (`#variant=N`, `#bandwidth=`,
/// `#resolution=`, `#audio=`, `#video=`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Overrides {
    /// The N-th variant listed (from 0), whatever its codecs.
    pub variant: Option<usize>,
    /// The bandwidth rule.
    pub bandwidth: Option<BandwidthPref>,
    /// The closest resolution not above this one.
    pub resolution: Option<(u32, u32)>,
    /// A language, a name or a group of audio renditions.
    pub audio: Option<String>,
    /// A video family to prefer.
    pub video: Option<VideoPref>,
}

/// An option that is known and has a value that cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the value of #{0} cannot be read")]
pub struct OptionError(pub &'static str);

impl Overrides {
    /// Reads the options this layer knows from `(key, value)` pairs; others
    /// (timeouts, headers...) are not its business and are skipped.
    ///
    /// # Errors
    /// [`OptionError`] naming a known key whose value is unreadable.
    pub fn from_options<'a>(options: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, OptionError> {
        let mut out = Self::default();
        for (key, value) in options {
            match key {
                "variant" => {
                    out.variant = Some(
                        usize::try_from(text::uint(value).ok_or(OptionError("variant"))?)
                            .map_err(|_| OptionError("variant"))?,
                    )
                }
                "bandwidth" => {
                    out.bandwidth = Some(match value {
                        "max" => BandwidthPref::Max,
                        "min" => BandwidthPref::Min,
                        bits => BandwidthPref::AtMost(text::uint(bits).ok_or(OptionError("bandwidth"))?),
                    });
                }
                "resolution" => out.resolution = Some(text::resolution(value).ok_or(OptionError("resolution"))?),
                "audio" if !value.is_empty() => out.audio = Some(value.to_owned()),
                "audio" => return Err(OptionError("audio")),
                "video" => {
                    out.video = Some(match value.to_ascii_lowercase().as_str() {
                        "h264" | "avc" => VideoPref::H264,
                        "h265" | "hevc" => VideoPref::H265,
                        _ => return Err(OptionError("video")),
                    });
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

/// What the choice came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Index into [`Master::variants`].
    pub variant: usize,
    /// Index into [`Master::renditions`] of the demuxed audio to read beside
    /// the variant, when the variant's audio is not in its own media.
    pub audio: Option<usize>,
    /// The same stream at other URIs (RFC 8216 6.3.4): tried when the chosen
    /// URI fails.
    pub backups: Vec<usize>,
    /// The other streams, best first, each once: what the engine falls back to
    /// when the chosen stream and its backups do not play.
    pub failover: Vec<usize>,
}

/// Why nothing can be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SelectError {
    /// The master lists no variant.
    #[error("the playlist lists no variant")]
    NoVariants,
    /// None has a codec oxrtc carries.
    #[error("{}", crate::codecs::NO_SUPPORTED_CODEC)]
    NoSupportedCodec,
    /// `#variant=` past the end.
    #[error("variant {index} does not exist: the playlist lists {count}")]
    VariantOutOfRange {
        /// What was asked.
        index: usize,
        /// What there is.
        count: usize,
    },
    /// `#audio=` matches no rendition.
    #[error("no audio rendition matches the requested one")]
    NoSuchAudio,
}

/// What a variant's codecs allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Assessment {
    /// 0: everything is carried (or unknown until probed); 1: the picture
    /// without some of the sound; 2: something, not the picture.
    tier: u8,
    /// A picture is carried (or may be: no `CODECS`).
    video: bool,
}

fn assess(variant: &Variant) -> Option<Assessment> {
    let Some(codecs) = variant.codecs.as_deref() else {
        return Some(Assessment { tier: 0, video: true });
    };
    let (mut video_ok, mut media_bad, mut audio_bad, mut any) = (false, false, false, false);
    let mut media = false;
    for entry in parse_codecs(codecs) {
        let class = entry.family.class();
        if matches!(class, Class::Text | Class::Data) {
            continue;
        }
        media = true;
        match codec_support(&entry.family) {
            Support::Supported(_) => {
                any = true;
                video_ok |= class == Class::Video;
            }
            Support::Unsupported(_) => {
                media_bad = true;
                audio_bad |= class != Class::Video;
            }
        }
    }
    if !media {
        // Only subtitles or metadata named: nothing to read.
        return None;
    }
    if !any {
        return None;
    }
    let tier = if !media_bad {
        0
    } else if video_ok && audio_bad {
        1
    } else {
        2
    };
    Some(Assessment { tier, video: video_ok })
}

fn has_family(variant: &Variant, pref: VideoPref) -> bool {
    variant.codecs.as_deref().is_some_and(|c| {
        parse_codecs(c).iter().any(|e| {
            matches!(
                (&e.family, pref),
                (Family::Avc { .. }, VideoPref::H264)
                    | (Family::Hevc { .. } | Family::DolbyVision { .. }, VideoPref::H265)
            )
        })
    })
}

/// Variants other than `index` that are the same stream at another URI.
pub fn backups_of(master: &Master, index: usize) -> Vec<usize> {
    let Some(chosen) = master.variants.get(index) else {
        return Vec::new();
    };
    master
        .variants
        .iter()
        .enumerate()
        .filter(|(i, v)| *i != index && v.same_stream_as(chosen))
        .map(|(i, _)| i)
        .collect()
}

/// The variant (and the audio rendition) to read.
///
/// # Errors
/// [`SelectError`].
pub fn select(master: &Master, overrides: &Overrides) -> Result<Selection, SelectError> {
    if master.variants.is_empty() {
        return Err(SelectError::NoVariants);
    }
    // Playable variants, best first: tier, then a picture before sound only,
    // then the highest average bandwidth, then the order listed.
    let mut ranked: Vec<(usize, Assessment)> =
        master.variants.iter().enumerate().filter_map(|(i, v)| assess(v).map(|a| (i, a))).collect();
    ranked.sort_by_key(|(i, a)| {
        (a.tier, !a.video, Reverse(master.variants.get(*i).map_or(0, Variant::typical_bandwidth)), *i)
    });
    let chosen = if let Some(n) = overrides.variant {
        if n >= master.variants.len() {
            return Err(SelectError::VariantOutOfRange { index: n, count: master.variants.len() });
        }
        n
    } else {
        let mut pool: Vec<usize> = ranked.iter().map(|(i, _)| *i).collect();
        if pool.is_empty() {
            return Err(SelectError::NoSupportedCodec);
        }
        let variants = &master.variants;
        let at = |i: usize| variants.get(i);
        if let Some(pref) = overrides.video {
            let preferred: Vec<usize> =
                pool.iter().copied().filter(|&i| at(i).is_some_and(|v| has_family(v, pref))).collect();
            if !preferred.is_empty() {
                pool = preferred;
            }
        }
        if let Some((w, h)) = overrides.resolution {
            narrow_resolution(&mut pool, master, w, h);
        }
        if let Some(rule) = overrides.bandwidth {
            narrow_bandwidth(&mut pool, master, rule);
        }
        pool.first().copied().ok_or(SelectError::NoSupportedCodec)?
    };
    let Some(variant) = master.variants.get(chosen) else {
        return Err(SelectError::NoVariants);
    };
    let backups = backups_of(master, chosen);
    let mut failover: Vec<usize> = Vec::new();
    for (i, _) in &ranked {
        let Some(v) = master.variants.get(*i) else { continue };
        if *i == chosen
            || backups.contains(i)
            || failover.iter().any(|&f| master.variants.get(f).is_some_and(|o| o.same_stream_as(v)))
        {
            continue;
        }
        failover.push(*i);
    }
    let audio = pick_audio(master, variant, overrides.audio.as_deref())?;
    Ok(Selection { variant: chosen, audio, backups, failover })
}

/// Keeps the variants of the closest resolution not above `w`x`h` (the
/// smallest when all are above); variants without a resolution only when none
/// has one.
fn narrow_resolution(pool: &mut Vec<usize>, master: &Master, w: u32, h: u32) {
    let size = |i: usize| master.variants.get(i).and_then(|v| v.resolution);
    let sizes: Vec<(u32, u32)> = pool.iter().filter_map(|&i| size(i)).collect();
    let area = |(a, b): (u32, u32)| u64::from(a) * u64::from(b);
    let best = sizes
        .iter()
        .copied()
        .filter(|&(a, b)| a <= w && b <= h)
        .max_by_key(|&s| area(s))
        .or_else(|| sizes.iter().copied().min_by_key(|&s| area(s)));
    if let Some(best) = best {
        pool.retain(|&i| size(i) == Some(best));
    }
}

fn narrow_bandwidth(pool: &mut Vec<usize>, master: &Master, rule: BandwidthPref) {
    let bw = |i: usize| master.variants.get(i).map_or(0, Variant::typical_bandwidth);
    let all: Vec<u64> = pool.iter().map(|&i| bw(i)).collect();
    let target = match rule {
        BandwidthPref::Max => all.iter().copied().max(),
        BandwidthPref::Min => all.iter().copied().min(),
        BandwidthPref::AtMost(bits) => {
            all.iter().copied().filter(|&b| b <= bits).max().or_else(|| all.iter().copied().min())
        }
    };
    if let Some(target) = target {
        pool.retain(|&i| bw(i) == target);
    }
}

/// The demuxed audio beside a variant: the rendition `wanted` names (language,
/// then name, then group), else the group's `DEFAULT`, then its `AUTOSELECT`,
/// then the first listed. `None` when the audio is in the variant's own media.
fn pick_audio(master: &Master, variant: &Variant, wanted: Option<&str>) -> Result<Option<usize>, SelectError> {
    let demuxed = |kind: RenditionType, group: &str| -> Vec<usize> {
        master
            .renditions
            .iter()
            .enumerate()
            .filter(|(_, r)| r.kind == kind && r.uri.is_some() && r.group_id == group)
            .map(|(i, _)| i)
            .collect()
    };
    let own_group = variant.audio.as_deref().map(|g| demuxed(RenditionType::Audio, g)).unwrap_or_default();
    let by_default = |list: &[usize]| -> Option<usize> {
        let r = |i: usize| master.renditions.get(i);
        list.iter()
            .copied()
            .find(|&i| r(i).is_some_and(|x| x.default))
            .or_else(|| list.iter().copied().find(|&i| r(i).is_some_and(|x| x.autoselect)))
            .or_else(|| list.first().copied())
    };
    let Some(wanted) = wanted else {
        return Ok(by_default(&own_group));
    };
    let all: Vec<usize> = (0..master.renditions.len())
        .filter(|&i| master.renditions.get(i).is_some_and(|r| r.kind == RenditionType::Audio && r.uri.is_some()))
        .collect();
    let rendition = |i: usize| master.renditions.get(i);
    let language = |list: &[usize]| {
        list.iter().copied().find(|&i| {
            rendition(i).is_some_and(|r| r.language.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(wanted)))
        })
    };
    let name = |list: &[usize]| {
        list.iter().copied().find(|&i| rendition(i).is_some_and(|r| r.name.eq_ignore_ascii_case(wanted)))
    };
    if let Some(hit) =
        language(&own_group).or_else(|| name(&own_group)).or_else(|| language(&all)).or_else(|| name(&all))
    {
        return Ok(Some(hit));
    }
    let group: Vec<usize> =
        all.iter().copied().filter(|&i| rendition(i).is_some_and(|r| r.group_id == wanted)).collect();
    if let Some(hit) = by_default(&group) {
        return Ok(Some(hit));
    }
    if own_group.is_empty() {
        // The variant carries its own sound: nothing to match against.
        return Ok(None);
    }
    Err(SelectError::NoSuchAudio)
}
