//! The configuration options of Media (ver10) and Media2 (ver20) (F18
//! OVA3): what a camera allows a profile to be set to. The video encoder's
//! options differ between the versions (codec elements in ver10, one
//! `Options` per codec with the limits as attributes in ver20) and are read
//! into one model; the audio encoder, video source and audio source options
//! have the same shape in both.

use crate::encoder::{AudioEncoding, MediaVersion, VideoEncoding};
use crate::op::{Operation, body, expect_request, expect_response};
use crate::tree::Node;
use crate::value::{
    Error, MAX_CONFIGS, MAX_ENTRIES, NodeExt, attr_or_kid_u32, f64_text, limited, parse_f64, parse_u32,
};
use crate::writer::{Writer, ns};

/// A `tt:IntRange` or `tt:FloatRange`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Range {
    /// The lowest value.
    pub min: f64,
    /// The highest value.
    pub max: f64,
}

/// What `Get...ConfigurationOptions` asks: the options for one configuration
/// or one profile, or in general.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OptionsQuery {
    /// `ConfigurationToken`.
    pub config_token: Option<String>,
    /// `ProfileToken`.
    pub profile_token: Option<String>,
}

/// What one video codec allows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VideoCodecOptions {
    /// The codec.
    pub encoding: VideoEncoding,
    /// The resolutions (`width`, `height`).
    pub resolutions: Vec<(u32, u32)>,
    /// The GOP length range.
    pub gov_length: Option<Range>,
    /// The frame rate range.
    pub fps: Option<Range>,
    /// The bitrate range, in kbit/s.
    pub bitrate: Option<Range>,
    /// The encoding interval range (ver10).
    pub encoding_interval: Option<Range>,
    /// The quality range.
    pub quality: Option<Range>,
    /// The profiles (`Main`, `High`...).
    pub profiles: Vec<String>,
}

/// What one audio codec allows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioOptions {
    /// The codec.
    pub encoding: AudioEncoding,
    /// The bitrates, in kbit/s.
    pub bitrates: Vec<u32>,
    /// The sample rates, in kHz.
    pub sample_rates: Vec<u32>,
}

/// What a video source configuration allows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VideoSourceOptions {
    /// The width range of the bounds.
    pub width: Option<Range>,
    /// The height range of the bounds.
    pub height: Option<Range>,
    /// The sources that can be chosen.
    pub source_tokens: Vec<String>,
}

fn range(node: &Node) -> Option<Range> {
    Some(Range { min: node.kid_f64("Min")?, max: node.kid_f64("Max")? })
}

fn range_kid(node: &Node, local: &str) -> Option<Range> {
    node.kid(local).and_then(range)
}

fn write_range(w: &mut Writer, local: &str, r: &Range) {
    w.open("tt", local, &[]);
    w.element("tt", "Min", &[], &f64_text(r.min));
    w.element("tt", "Max", &[], &f64_text(r.max));
    w.close("tt", local);
}

/// A space-separated list attribute (`"25 30"`) as numbers.
fn list_attr(node: &Node, local: &str) -> Vec<f64> {
    node.attr_any(local)
        .map(|t| t.split_whitespace().filter_map(parse_f64).take(MAX_ENTRIES).collect())
        .unwrap_or_default()
}

fn span(values: &[f64]) -> Option<Range> {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (!values.is_empty()).then_some(Range { min, max })
}

fn resolutions(node: &Node) -> Vec<(u32, u32)> {
    let one = |r: &Node| Some((attr_or_kid_u32(r, "Width")?, attr_or_kid_u32(r, "Height")?));
    limited(node.kids("ResolutionsAvailable").filter_map(one), MAX_ENTRIES).0
}

fn texts(node: &Node, local: &str) -> Vec<String> {
    limited(node.kids(local).map(|n| n.text_of().to_string()).filter(|t| !t.is_empty()), MAX_ENTRIES).0
}

fn parse_codec_v10(codec: &Node, encoding: VideoEncoding, quality: Option<Range>) -> VideoCodecOptions {
    let mut profiles = texts(codec, "H264ProfilesSupported");
    profiles.extend(texts(codec, "H265ProfilesSupported"));
    profiles.extend(texts(codec, "Mpeg4ProfilesSupported"));
    VideoCodecOptions {
        encoding,
        resolutions: resolutions(codec),
        gov_length: range_kid(codec, "GovLengthRange"),
        fps: range_kid(codec, "FrameRateRange"),
        bitrate: range_kid(codec, "BitrateRange")
            .or_else(|| codec.path(&["Extension", "BitrateRange"]).and_then(range)),
        encoding_interval: range_kid(codec, "EncodingIntervalRange"),
        quality,
        profiles,
    }
}

fn parse_codec_v20(o: &Node) -> VideoCodecOptions {
    VideoCodecOptions {
        encoding: o.kid_text("Encoding").map(VideoEncoding::from_wire).unwrap_or_default(),
        resolutions: resolutions(o),
        gov_length: span(&list_attr(o, "GovLengthRange")),
        fps: span(&list_attr(o, "FrameRatesSupported")),
        bitrate: range_kid(o, "BitrateRange"),
        encoding_interval: None,
        quality: range_kid(o, "QualityRange"),
        profiles: o
            .attr_any("ProfilesSupported")
            .map(|t| t.split_whitespace().map(str::to_string).take(MAX_ENTRIES).collect())
            .unwrap_or_default(),
    }
}

/// Reads the video encoder options of an answer of `version`.
pub fn parse_video_encoder_options(b: &Node, version: MediaVersion) -> Vec<VideoCodecOptions> {
    match version {
        MediaVersion::V20 => limited(b.kids("Options").map(parse_codec_v20), MAX_CONFIGS).0,
        MediaVersion::V10 => {
            let Some(o) = b.kid("Options") else { return Vec::new() };
            let quality = range_kid(o, "QualityRange");
            ["JPEG", "MPEG4", "H264", "H265"]
                .iter()
                .filter_map(|n| o.kid(n).map(|c| parse_codec_v10(c, VideoEncoding::from_wire(n), quality)))
                .collect()
        }
    }
}

fn write_resolutions(w: &mut Writer, list: &[(u32, u32)]) {
    for (width, height) in list {
        w.open("tt", "ResolutionsAvailable", &[]);
        w.element("tt", "Width", &[], &width.to_string());
        w.element("tt", "Height", &[], &height.to_string());
        w.close("tt", "ResolutionsAvailable");
    }
}

/// Writes the video encoder options of `version`, inside the answer's body.
pub fn write_video_encoder_options(w: &mut Writer, p: &str, version: MediaVersion, codecs: &[VideoCodecOptions]) {
    match version {
        MediaVersion::V20 => {
            for c in codecs {
                let gov = c.gov_length.map(|r| format!("{} {}", f64_text(r.min), f64_text(r.max)));
                let fps = c.fps.map(|r| format!("{} {}", f64_text(r.min), f64_text(r.max)));
                let profiles = c.profiles.join(" ");
                let mut attrs: Vec<(&str, &str)> = Vec::new();
                if let Some(g) = &gov {
                    attrs.push(("GovLengthRange", g));
                }
                if let Some(f) = &fps {
                    attrs.push(("FrameRatesSupported", f));
                }
                if !profiles.is_empty() {
                    attrs.push(("ProfilesSupported", &profiles));
                }
                w.open(p, "Options", &attrs);
                w.element("tt", "Encoding", &[], c.encoding.to_wire());
                if let Some(q) = &c.quality {
                    write_range(w, "QualityRange", q);
                }
                write_resolutions(w, &c.resolutions);
                if let Some(b) = &c.bitrate {
                    write_range(w, "BitrateRange", b);
                }
                w.close(p, "Options");
            }
        }
        MediaVersion::V10 => {
            w.open(p, "Options", &[]);
            write_range(w, "QualityRange", &codecs.iter().find_map(|c| c.quality).unwrap_or_default());
            for c in codecs {
                let (name, profile_key) = match c.encoding {
                    VideoEncoding::Jpeg => ("JPEG", ""),
                    VideoEncoding::Mpeg4 => ("MPEG4", "Mpeg4ProfilesSupported"),
                    VideoEncoding::H264 => ("H264", "H264ProfilesSupported"),
                    _ => continue,
                };
                w.open("tt", name, &[]);
                write_resolutions(w, &c.resolutions);
                if name != "JPEG" {
                    write_range(w, "GovLengthRange", &c.gov_length.unwrap_or_default());
                }
                write_range(w, "FrameRateRange", &c.fps.unwrap_or_default());
                write_range(w, "EncodingIntervalRange", &c.encoding_interval.unwrap_or(Range { min: 1.0, max: 1.0 }));
                for pr in &c.profiles {
                    w.element("tt", profile_key, &[], pr);
                }
                w.close("tt", name);
            }
            w.close(p, "Options");
        }
    }
}

fn items(node: &Node, local: &str) -> Vec<u32> {
    let list = node.kid(local);
    let texts = list.into_iter().flat_map(|l| l.kids("Items")).map(|i| i.text_of());
    texts.flat_map(str::split_whitespace).filter_map(parse_u32).take(MAX_ENTRIES).collect()
}

/// Reads the audio encoder options (the same in both versions).
pub fn parse_audio_encoder_options(b: &Node) -> Vec<AudioOptions> {
    let one = |o: &Node| AudioOptions {
        encoding: o.kid_text("Encoding").map(AudioEncoding::from_wire).unwrap_or_default(),
        bitrates: items(o, "BitrateList"),
        sample_rates: items(o, "SampleRateList"),
    };
    limited(b.kids("Options").map(one), MAX_CONFIGS).0
}

/// Writes the audio encoder options of `version`.
pub fn write_audio_encoder_options(w: &mut Writer, p: &str, version: MediaVersion, list: &[AudioOptions]) {
    for o in list {
        let join = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(" ");
        w.open(p, "Options", &[]);
        w.element("tt", "Encoding", &[], o.encoding.to_wire(version));
        w.open("tt", "BitrateList", &[]);
        w.element("tt", "Items", &[], &join(&o.bitrates));
        w.close("tt", "BitrateList");
        w.open("tt", "SampleRateList", &[]);
        w.element("tt", "Items", &[], &join(&o.sample_rates));
        w.close("tt", "SampleRateList");
        w.close(p, "Options");
    }
}

/// Reads the video source options.
pub fn parse_video_source_options(b: &Node) -> VideoSourceOptions {
    let o = b.kid("Options").unwrap_or(b);
    let bounds = o.kid("BoundsRange");
    VideoSourceOptions {
        width: bounds.and_then(|r| range_kid(r, "WidthRange")),
        height: bounds.and_then(|r| range_kid(r, "HeightRange")),
        source_tokens: texts(o, "VideoSourceTokensAvailable"),
    }
}

/// Writes the video source options.
pub fn write_video_source_options(w: &mut Writer, p: &str, o: &VideoSourceOptions) {
    w.open(p, "Options", &[]);
    w.open("tt", "BoundsRange", &[]);
    write_range(w, "XRange", &Range::default());
    write_range(w, "YRange", &Range::default());
    write_range(w, "WidthRange", &o.width.unwrap_or_default());
    write_range(w, "HeightRange", &o.height.unwrap_or_default());
    w.close("tt", "BoundsRange");
    for t in &o.source_tokens {
        w.element("tt", "VideoSourceTokensAvailable", &[], t);
    }
    w.close(p, "Options");
}

/// Reads the audio source options: the inputs that can be chosen.
pub fn parse_audio_source_options(b: &Node) -> Vec<String> {
    texts(b.kid("Options").unwrap_or(b), "InputTokensAvailable")
}

/// Writes the audio source options.
pub fn write_audio_source_options(w: &mut Writer, p: &str, tokens: &[String]) {
    w.open(p, "Options", &[]);
    for t in tokens {
        w.element("tt", "InputTokensAvailable", &[], t);
    }
    w.close(p, "Options");
}

fn write_query(w: &mut Writer, p: &str, q: &OptionsQuery) {
    if let Some(t) = &q.config_token {
        w.element(p, "ConfigurationToken", &[], t);
    }
    if let Some(t) = &q.profile_token {
        w.element(p, "ProfileToken", &[], t);
    }
}

fn parse_query(b: &Node) -> OptionsQuery {
    OptionsQuery {
        config_token: b.kid_text("ConfigurationToken").map(str::to_string),
        profile_token: b.kid_text("ProfileToken").map(str::to_string),
    }
}

/// Declares one `Get...ConfigurationOptions` operation.
macro_rules! options_op {
    ($(#[$doc:meta])* $name:ident, $ns:expr, $opname:literal, $ty:ty, $parse:expr, $write:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = $ns;
            const NAME: &'static str = $opname;
            type Request = OptionsQuery;
            type Response = $ty;

            fn build_request(q: &OptionsQuery) -> String {
                body(Self::NS, Self::NAME, |w, p| write_query(w, p, q))
            }

            fn parse_request(b: &Node) -> Result<OptionsQuery, Error> {
                expect_request::<Self>(b)?;
                Ok(parse_query(b))
            }

            fn build_response(r: &$ty) -> String {
                body(Self::NS, concat!($opname, "Response"), |w, p| ($write)(w, p, r))
            }

            fn parse_response(b: &Node) -> Result<$ty, Error> {
                expect_response::<Self>(b)?;
                Ok(($parse)(b))
            }
        }
    };
}

options_op!(
    /// Media ver10 `GetVideoEncoderConfigurationOptions`.
    GetVideoEncoderConfigurationOptions,
    ns::TRT,
    "GetVideoEncoderConfigurationOptions",
    Vec<VideoCodecOptions>,
    |b: &Node| parse_video_encoder_options(b, MediaVersion::V10),
    |w: &mut Writer, p: &str, r: &Vec<VideoCodecOptions>| write_video_encoder_options(w, p, MediaVersion::V10, r)
);
options_op!(
    /// Media ver10 `GetAudioEncoderConfigurationOptions`.
    GetAudioEncoderConfigurationOptions,
    ns::TRT,
    "GetAudioEncoderConfigurationOptions",
    Vec<AudioOptions>,
    parse_audio_encoder_options,
    |w: &mut Writer, p: &str, r: &Vec<AudioOptions>| write_audio_encoder_options(w, p, MediaVersion::V10, r)
);
options_op!(
    /// Media ver10 `GetVideoSourceConfigurationOptions`.
    GetVideoSourceConfigurationOptions,
    ns::TRT,
    "GetVideoSourceConfigurationOptions",
    VideoSourceOptions,
    parse_video_source_options,
    write_video_source_options
);
options_op!(
    /// Media ver10 `GetAudioSourceConfigurationOptions`.
    GetAudioSourceConfigurationOptions,
    ns::TRT,
    "GetAudioSourceConfigurationOptions",
    Vec<String>,
    parse_audio_source_options,
    |w: &mut Writer, p: &str, r: &Vec<String>| write_audio_source_options(w, p, r)
);

/// Media2 (ver20) versions of the same four operations.
pub mod v20 {
    use super::*;

    options_op!(
        /// Media2 `GetVideoEncoderConfigurationOptions`.
        GetVideoEncoderConfigurationOptions,
        ns::TR2,
        "GetVideoEncoderConfigurationOptions",
        Vec<VideoCodecOptions>,
        |b: &Node| parse_video_encoder_options(b, MediaVersion::V20),
        |w: &mut Writer, p: &str, r: &Vec<VideoCodecOptions>| write_video_encoder_options(w, p, MediaVersion::V20, r)
    );
    options_op!(
        /// Media2 `GetAudioEncoderConfigurationOptions`.
        GetAudioEncoderConfigurationOptions,
        ns::TR2,
        "GetAudioEncoderConfigurationOptions",
        Vec<AudioOptions>,
        parse_audio_encoder_options,
        |w: &mut Writer, p: &str, r: &Vec<AudioOptions>| write_audio_encoder_options(w, p, MediaVersion::V20, r)
    );
    options_op!(
        /// Media2 `GetVideoSourceConfigurationOptions`.
        GetVideoSourceConfigurationOptions,
        ns::TR2,
        "GetVideoSourceConfigurationOptions",
        VideoSourceOptions,
        parse_video_source_options,
        write_video_source_options
    );
    options_op!(
        /// Media2 `GetAudioSourceConfigurationOptions`.
        GetAudioSourceConfigurationOptions,
        ns::TR2,
        "GetAudioSourceConfigurationOptions",
        Vec<String>,
        parse_audio_source_options,
        |w: &mut Writer, p: &str, r: &Vec<String>| write_audio_source_options(w, p, r)
    );
}
