//! The video and audio encoder configurations (F18 OVA3), read from Media
//! (ver10) and Media2 (ver20) alike. The two versions put the same facts in
//! different places (the H.264 profile and the GOP length are children of an
//! `H264` element in ver10 and attributes of the encoder in ver20), so one
//! lenient parser looks in both, and the writer takes the version.

use crate::config::write_multicast;
use crate::tree::Node;
use crate::value::{NodeExt, attr_or_kid_u32, bool_text, f64_text, parse_bool, parse_f64, parse_u32};
use crate::writer::Writer;

/// Which Media service's element names are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaVersion {
    /// Media, `http://www.onvif.org/ver10/media/wsdl`.
    V10,
    /// Media2, `http://www.onvif.org/ver20/media/wsdl`.
    V20,
}

/// A video codec.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum VideoEncoding {
    /// H.264 (`H264`, also read from `H.264` and `AVC`).
    #[default]
    H264,
    /// H.265 (`H265`, also read from `H.265` and `HEVC`).
    H265,
    /// Motion JPEG (`JPEG`, also read from `MJPEG`).
    Jpeg,
    /// MPEG-4 part 2.
    Mpeg4,
    /// Anything else, as the camera wrote it.
    Other(String),
}

impl VideoEncoding {
    /// Reads the camera's name for a codec, in any case.
    pub fn from_wire(text: &str) -> VideoEncoding {
        match text.trim().to_ascii_lowercase().as_str() {
            "h264" | "h.264" | "avc" => VideoEncoding::H264,
            "h265" | "h.265" | "hevc" => VideoEncoding::H265,
            "jpeg" | "mjpeg" | "mjpg" => VideoEncoding::Jpeg,
            "mpeg4" | "mpeg-4" => VideoEncoding::Mpeg4,
            _ => VideoEncoding::Other(text.trim().to_string()),
        }
    }

    /// The name both Media versions write.
    pub fn to_wire(&self) -> &str {
        match self {
            VideoEncoding::H264 => "H264",
            VideoEncoding::H265 => "H265",
            VideoEncoding::Jpeg => "JPEG",
            VideoEncoding::Mpeg4 => "MPEG4",
            VideoEncoding::Other(s) => s,
        }
    }
}

/// An audio codec.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AudioEncoding {
    /// G.711 as Media (ver10) names it (law not said).
    #[default]
    G711,
    /// G.711 mu-law, Media2's `PCMU`.
    Pcmu,
    /// G.711 A-law, Media2's `PCMA`.
    Pcma,
    /// G.726.
    G726,
    /// AAC (`AAC`, `MP4A-LATM`, `MPEG4-GENERIC`).
    Aac,
    /// Opus.
    Opus,
    /// Anything else, as the camera wrote it.
    Other(String),
}

impl AudioEncoding {
    /// Reads the camera's name for a codec, in any case.
    pub fn from_wire(text: &str) -> AudioEncoding {
        match text.trim().to_ascii_lowercase().as_str() {
            "g711" | "g.711" => AudioEncoding::G711,
            "pcmu" => AudioEncoding::Pcmu,
            "pcma" => AudioEncoding::Pcma,
            "g726" | "g.726" => AudioEncoding::G726,
            "aac" | "mp4a-latm" | "mpeg4-generic" => AudioEncoding::Aac,
            "opus" => AudioEncoding::Opus,
            _ => AudioEncoding::Other(text.trim().to_string()),
        }
    }

    /// The name `version` writes: ver10 knows G711, G726 and AAC, ver20
    /// names the G.711 laws and `MP4A-LATM`.
    pub fn to_wire(&self, version: MediaVersion) -> &str {
        match (self, version) {
            (AudioEncoding::G711, MediaVersion::V10)
            | (AudioEncoding::Pcmu | AudioEncoding::Pcma, MediaVersion::V10) => "G711",
            (AudioEncoding::G711 | AudioEncoding::Pcmu, MediaVersion::V20) => "PCMU",
            (AudioEncoding::Pcma, MediaVersion::V20) => "PCMA",
            (AudioEncoding::G726, _) => "G726",
            (AudioEncoding::Aac, MediaVersion::V10) => "AAC",
            (AudioEncoding::Aac, MediaVersion::V20) => "MP4A-LATM",
            (AudioEncoding::Opus, _) => "opus",
            (AudioEncoding::Other(s), _) => s,
        }
    }
}

/// A video encoder configuration.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VideoEncoderConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The codec.
    pub encoding: VideoEncoding,
    /// Picture width (0 when the answer gave none).
    pub width: u32,
    /// Picture height (0 when the answer gave none).
    pub height: u32,
    /// Frame-rate limit.
    pub fps: Option<f64>,
    /// Bitrate limit, in kbit/s.
    pub bitrate: Option<u32>,
    /// Frames between two key frames.
    pub gov_length: Option<u32>,
    /// The codec's profile (`Main`, `High`...).
    pub profile: Option<String>,
    /// Quality, as the camera scales it.
    pub quality: Option<f64>,
    /// Encoding interval (ver10).
    pub encoding_interval: Option<u32>,
    /// Constant bit rate (ver20).
    pub constant_bitrate: Option<bool>,
}

/// An audio encoder configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioEncoderConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The codec.
    pub encoding: AudioEncoding,
    /// Bitrate, in kbit/s.
    pub bitrate: Option<u32>,
    /// Sample rate, in kHz.
    pub sample_rate: Option<u32>,
}

fn token(node: &Node) -> String {
    node.attr_any("token").unwrap_or_default().to_string()
}

fn name(node: &Node) -> String {
    node.kid_text("Name").unwrap_or_default().to_string()
}

/// Reads a video encoder configuration from `node` (either version).
pub fn parse_video_encoder(node: &Node) -> VideoEncoderConfig {
    let codec_el = ["H264", "H265", "MPEG4"].iter().find_map(|n| node.kid(n));
    let gov = node
        .attr_any("GovLength")
        .and_then(parse_u32)
        .or_else(|| node.kid_u32("GovLength"))
        .or_else(|| codec_el.and_then(|c| c.kid_u32("GovLength")));
    let profile = node
        .attr_any("Profile")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .or_else(|| {
            codec_el.and_then(|c| {
                c.kid_text("H264Profile").or_else(|| c.kid_text("H265Profile")).or_else(|| c.kid_text("Mpeg4Profile"))
            })
        })
        .map(str::to_string);
    let res = node.kid("Resolution");
    let rate = node.kid("RateControl");
    VideoEncoderConfig {
        token: token(node),
        name: name(node),
        encoding: node.kid_text("Encoding").map(VideoEncoding::from_wire).unwrap_or_default(),
        width: res.and_then(|r| attr_or_kid_u32(r, "Width")).unwrap_or(0),
        height: res.and_then(|r| attr_or_kid_u32(r, "Height")).unwrap_or(0),
        fps: rate.and_then(|r| r.kid_f64("FrameRateLimit")),
        bitrate: rate.and_then(|r| r.kid_u32("BitrateLimit")),
        gov_length: gov,
        profile,
        quality: node.kid_f64("Quality"),
        encoding_interval: rate.and_then(|r| r.kid_u32("EncodingInterval")),
        constant_bitrate: rate.and_then(|r| r.attr_any("ConstantBitRate")).and_then(parse_bool),
    }
}

/// Reads an audio encoder configuration from `node` (either version).
pub fn parse_audio_encoder(node: &Node) -> AudioEncoderConfig {
    AudioEncoderConfig {
        token: token(node),
        name: name(node),
        encoding: node.kid_text("Encoding").map(AudioEncoding::from_wire).unwrap_or_default(),
        bitrate: node.kid_text("Bitrate").and_then(parse_u32),
        sample_rate: node.kid_text("SampleRate").and_then(parse_f64).map(|v| v.round() as u32),
    }
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`, in the shape of
/// `version` (the elements the schema orders: `Name`, `UseCount`,
/// `Encoding`, `Resolution`, then the version's own).
pub fn write_video_encoder(
    w: &mut Writer,
    root_prefix: &str,
    root_local: &str,
    version: MediaVersion,
    cfg: &VideoEncoderConfig,
) {
    let fps = cfg.fps.map(f64_text).unwrap_or_else(|| "30".into());
    let bitrate = cfg.bitrate.unwrap_or(0).to_string();
    let gov = cfg.gov_length.map(|g| g.to_string());
    match version {
        MediaVersion::V10 => w.open(root_prefix, root_local, &[("token", &cfg.token)]),
        MediaVersion::V20 => {
            let mut attrs: Vec<(&str, &str)> = vec![("token", &cfg.token)];
            if let Some(g) = &gov {
                attrs.push(("GovLength", g));
            }
            if let Some(p) = &cfg.profile {
                attrs.push(("Profile", p));
            }
            w.open(root_prefix, root_local, &attrs)
        }
    };
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    w.element("tt", "Encoding", &[], cfg.encoding.to_wire());
    w.open("tt", "Resolution", &[]);
    w.element("tt", "Width", &[], &cfg.width.to_string());
    w.element("tt", "Height", &[], &cfg.height.to_string());
    w.close("tt", "Resolution");
    match version {
        MediaVersion::V10 => {
            w.element("tt", "Quality", &[], &f64_text(cfg.quality.unwrap_or(0.0)));
            w.open("tt", "RateControl", &[]);
            w.element("tt", "FrameRateLimit", &[], &fps);
            w.element("tt", "EncodingInterval", &[], &cfg.encoding_interval.unwrap_or(1).to_string());
            w.element("tt", "BitrateLimit", &[], &bitrate);
            w.close("tt", "RateControl");
            let (el, key) = match cfg.encoding {
                VideoEncoding::Mpeg4 => (Some("MPEG4"), "Mpeg4Profile"),
                VideoEncoding::H264 => (Some("H264"), "H264Profile"),
                _ => (None, ""),
            };
            if let Some(el) = el {
                w.open("tt", el, &[]);
                w.element("tt", "GovLength", &[], &gov.unwrap_or_else(|| "30".into()));
                let default = if el == "H264" { "Main" } else { "SP" };
                w.element("tt", key, &[], cfg.profile.as_deref().unwrap_or(default));
                w.close("tt", el);
            }
            write_multicast(w);
            w.element("tt", "SessionTimeout", &[], "PT60S");
        }
        MediaVersion::V20 => {
            let mut attrs: Vec<(&str, &str)> = Vec::new();
            if let Some(c) = cfg.constant_bitrate {
                attrs.push(("ConstantBitRate", bool_text(c)));
            }
            w.open("tt", "RateControl", &attrs);
            w.element("tt", "FrameRateLimit", &[], &fps);
            w.element("tt", "BitrateLimit", &[], &bitrate);
            w.close("tt", "RateControl");
            write_multicast(w);
            w.element("tt", "Quality", &[], &f64_text(cfg.quality.unwrap_or(0.0)));
        }
    }
    w.close(root_prefix, root_local);
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`.
pub fn write_audio_encoder(
    w: &mut Writer,
    root_prefix: &str,
    root_local: &str,
    version: MediaVersion,
    cfg: &AudioEncoderConfig,
) {
    w.open(root_prefix, root_local, &[("token", &cfg.token)]);
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    w.element("tt", "Encoding", &[], cfg.encoding.to_wire(version));
    if version == MediaVersion::V20 {
        write_multicast(w);
    }
    w.element("tt", "Bitrate", &[], &cfg.bitrate.unwrap_or(64).to_string());
    w.element("tt", "SampleRate", &[], &cfg.sample_rate.unwrap_or(8).to_string());
    if version == MediaVersion::V10 {
        write_multicast(w);
        w.element("tt", "SessionTimeout", &[], "PT60S");
    }
    w.close(root_prefix, root_local);
}
