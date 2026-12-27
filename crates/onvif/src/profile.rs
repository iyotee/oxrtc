//! A media profile (F18 OVA3), the unit a client picks to get a stream:
//! its token and name, and the configurations it ties together. Media
//! (ver10) writes a `tt:Profile` whose configurations are direct children;
//! Media2 (ver20) wraps them in `Configurations`, each as the profile's own
//! element. One parser reads both, one writer takes the version.

use crate::config::{
    AudioSourceConfig, MetadataConfig, PtzConfig, VideoSourceConfig, parse_audio_source, parse_metadata, parse_ptz,
    parse_video_source, write_audio_source, write_metadata, write_ptz, write_video_source,
};
use crate::encoder::{
    AudioEncoderConfig, MediaVersion, VideoEncoderConfig, parse_audio_encoder, parse_video_encoder,
    write_audio_encoder, write_video_encoder,
};
use crate::tree::Node;
use crate::value::{NodeExt, bool_text, parse_bool};
use crate::writer::Writer;

/// One media profile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    /// Its token, the key every other call takes.
    pub token: String,
    /// Its name.
    pub name: String,
    /// Whether the device forbids deleting it.
    pub fixed: bool,
    /// The video source configuration.
    pub video_source: Option<VideoSourceConfig>,
    /// The audio source configuration.
    pub audio_source: Option<AudioSourceConfig>,
    /// The video encoder configuration (a profile may have none).
    pub video_encoder: Option<VideoEncoderConfig>,
    /// The audio encoder configuration.
    pub audio_encoder: Option<AudioEncoderConfig>,
    /// The PTZ configuration.
    pub ptz: Option<PtzConfig>,
    /// The metadata configuration.
    pub metadata: Option<MetadataConfig>,
}

impl Profile {
    /// Whether the profile has a video encoder (a stream to pick).
    pub fn has_video(&self) -> bool {
        self.video_encoder.is_some()
    }
}

/// Reads one profile from `node` (`Profiles` or `Profile` of either Media
/// version). The configurations are looked for as direct children (ver10)
/// and under `Configurations` (ver20), by their ver10 or ver20 names.
pub fn parse_profile(node: &Node) -> Profile {
    let holder = node.kid("Configurations").unwrap_or(node);
    let find = |names: &[&str]| names.iter().find_map(|n| holder.kid(n));
    Profile {
        token: node.attr_any("token").unwrap_or_default().to_string(),
        name: node.kid_text("Name").unwrap_or_default().to_string(),
        fixed: node.attr_any("fixed").and_then(parse_bool).unwrap_or(false),
        video_source: find(&["VideoSourceConfiguration", "VideoSource"]).map(parse_video_source),
        audio_source: find(&["AudioSourceConfiguration", "AudioSource"]).map(parse_audio_source),
        video_encoder: find(&["VideoEncoderConfiguration", "VideoEncoder"]).map(parse_video_encoder),
        audio_encoder: find(&["AudioEncoderConfiguration", "AudioEncoder"]).map(parse_audio_encoder),
        ptz: find(&["PTZConfiguration", "PTZ"]).map(parse_ptz),
        metadata: find(&["MetadataConfiguration", "Metadata"]).map(parse_metadata),
    }
}

/// Writes `profile` as `<root_prefix:root_local token="..." fixed="...">`
/// in the shape of `version`: ver10's elements in `tt` in the schema's
/// order, ver20's `tr2:Name` and `tr2:Configurations`.
pub fn write_profile(w: &mut Writer, root_prefix: &str, root_local: &str, version: MediaVersion, p: &Profile) {
    w.open(root_prefix, root_local, &[("token", &p.token), ("fixed", bool_text(p.fixed))]);
    match version {
        MediaVersion::V10 => {
            w.element("tt", "Name", &[], &p.name);
            if let Some(c) = &p.video_source {
                write_video_source(w, "tt", "VideoSourceConfiguration", c);
            }
            if let Some(c) = &p.audio_source {
                write_audio_source(w, "tt", "AudioSourceConfiguration", c);
            }
            if let Some(c) = &p.video_encoder {
                write_video_encoder(w, "tt", "VideoEncoderConfiguration", version, c);
            }
            if let Some(c) = &p.audio_encoder {
                write_audio_encoder(w, "tt", "AudioEncoderConfiguration", version, c);
            }
            if let Some(c) = &p.ptz {
                write_ptz(w, "tt", "PTZConfiguration", c);
            }
            if let Some(c) = &p.metadata {
                write_metadata(w, "tt", "MetadataConfiguration", c);
            }
        }
        MediaVersion::V20 => {
            w.element("tr2", "Name", &[], &p.name);
            let any = p.video_source.is_some()
                || p.audio_source.is_some()
                || p.video_encoder.is_some()
                || p.audio_encoder.is_some()
                || p.ptz.is_some()
                || p.metadata.is_some();
            if any {
                w.open("tr2", "Configurations", &[]);
                if let Some(c) = &p.video_source {
                    write_video_source(w, "tr2", "VideoSource", c);
                }
                if let Some(c) = &p.audio_source {
                    write_audio_source(w, "tr2", "AudioSource", c);
                }
                if let Some(c) = &p.video_encoder {
                    write_video_encoder(w, "tr2", "VideoEncoder", version, c);
                }
                if let Some(c) = &p.audio_encoder {
                    write_audio_encoder(w, "tr2", "AudioEncoder", version, c);
                }
                if let Some(c) = &p.ptz {
                    write_ptz(w, "tr2", "PTZ", c);
                }
                if let Some(c) = &p.metadata {
                    write_metadata(w, "tr2", "Metadata", c);
                }
                w.close("tr2", "Configurations");
            }
        }
    }
    w.close(root_prefix, root_local);
}
