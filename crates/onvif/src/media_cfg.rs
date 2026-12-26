//! Media (ver10) configuration messages (F18 OVA3): the physical video and
//! audio sources, and the video source, audio source, video encoder, audio
//! encoder and metadata configurations, each as a list (`Get...Configurations`)
//! and, but for the metadata ones, singly by token (`Get...Configuration`).
//! Their options are in [`crate::media_opt`]; Media2's list calls are in
//! [`crate::media2_cfg`].

use crate::config::{
    AudioSourceConfig, MetadataConfig, VideoSourceConfig, parse_audio_source, parse_metadata, parse_video_source,
    write_audio_source, write_metadata, write_video_source,
};
use crate::encoder::{
    AudioEncoderConfig, MediaVersion, VideoEncoderConfig, parse_audio_encoder, parse_video_encoder,
    write_audio_encoder, write_video_encoder,
};
use crate::op::{Operation, body, expect_request, expect_response, unit_request};
use crate::tree::Node;
use crate::value::{Error, MAX_CONFIGS, NodeExt, attr_or_kid_u32, limited, parse_f64};
use crate::writer::ns;

/// A physical video source (`tt:VideoSource`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VideoSource {
    /// Its token.
    pub token: String,
    /// Its frame rate.
    pub framerate: f64,
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// A physical audio source (`tt:AudioSource`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioSource {
    /// Its token.
    pub token: String,
    /// Its channel count.
    pub channels: u32,
}

/// `GetVideoSources`.
pub struct GetVideoSources;

impl Operation for GetVideoSources {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetVideoSources";
    type Request = ();
    type Response = Vec<VideoSource>;
    unit_request!();

    fn build_response(r: &Vec<VideoSource>) -> String {
        body(Self::NS, "GetVideoSourcesResponse", |w, p| {
            for s in r {
                w.open(p, "VideoSources", &[("token", &s.token)]);
                w.element("tt", "Framerate", &[], &crate::value::f64_text(s.framerate));
                w.open("tt", "Resolution", &[]);
                w.element("tt", "Width", &[], &s.width.to_string());
                w.element("tt", "Height", &[], &s.height.to_string());
                w.close("tt", "Resolution");
                w.close(p, "VideoSources");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<Vec<VideoSource>, Error> {
        expect_response::<Self>(b)?;
        let one = |n: &Node| {
            let res = n.kid("Resolution");
            VideoSource {
                token: n.attr_any("token").unwrap_or_default().to_string(),
                framerate: n.kid_text("Framerate").and_then(parse_f64).unwrap_or(0.0),
                width: res.and_then(|r| attr_or_kid_u32(r, "Width")).unwrap_or(0),
                height: res.and_then(|r| attr_or_kid_u32(r, "Height")).unwrap_or(0),
            }
        };
        Ok(limited(b.kids("VideoSources").map(one), MAX_CONFIGS).0)
    }
}

/// `GetAudioSources`.
pub struct GetAudioSources;

impl Operation for GetAudioSources {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetAudioSources";
    type Request = ();
    type Response = Vec<AudioSource>;
    unit_request!();

    fn build_response(r: &Vec<AudioSource>) -> String {
        body(Self::NS, "GetAudioSourcesResponse", |w, p| {
            for s in r {
                w.open(p, "AudioSources", &[("token", &s.token)]);
                w.element("tt", "Channels", &[], &s.channels.to_string());
                w.close(p, "AudioSources");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<Vec<AudioSource>, Error> {
        expect_response::<Self>(b)?;
        let one = |n: &Node| AudioSource {
            token: n.attr_any("token").unwrap_or_default().to_string(),
            channels: n.kid_u32("Channels").unwrap_or(1),
        };
        Ok(limited(b.kids("AudioSources").map(one), MAX_CONFIGS).0)
    }
}

/// Declares `Get<X>Configurations` (no request parameter, `Configurations`
/// in the answer) of Media ver10.
macro_rules! list_op {
    ($(#[$doc:meta])* $name:ident, $resp:literal, $ty:ty, $parse:expr, $write:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TRT;
            const NAME: &'static str = stringify!($name);
            type Request = ();
            type Response = Vec<$ty>;
            unit_request!();

            fn build_response(r: &Vec<$ty>) -> String {
                body(Self::NS, $resp, |w, p| {
                    for c in r {
                        ($write)(w, p, "Configurations", c);
                    }
                })
            }

            fn parse_response(b: &Node) -> Result<Vec<$ty>, Error> {
                expect_response::<Self>(b)?;
                Ok(limited(b.kids("Configurations").map($parse), MAX_CONFIGS).0)
            }
        }
    };
}

/// Declares `Get<X>Configuration` (a `ConfigurationToken` request, one
/// `Configuration` in the answer) of Media ver10.
macro_rules! single_op {
    ($(#[$doc:meta])* $name:ident, $resp:literal, $ty:ty, $parse:expr, $write:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TRT;
            const NAME: &'static str = stringify!($name);
            type Request = String;
            type Response = $ty;

            fn build_request(token: &String) -> String {
                body(Self::NS, Self::NAME, |w, p| {
                    w.element(p, "ConfigurationToken", &[], token);
                })
            }

            fn parse_request(b: &Node) -> Result<String, Error> {
                expect_request::<Self>(b)?;
                b.kid_text("ConfigurationToken").map(str::to_string).ok_or(Error::Missing("ConfigurationToken"))
            }

            fn build_response(r: &$ty) -> String {
                body(Self::NS, $resp, |w, p| ($write)(w, p, "Configuration", r))
            }

            fn parse_response(b: &Node) -> Result<$ty, Error> {
                expect_response::<Self>(b)?;
                // The WSDL names the element `Configuration`; go2rtc 1.9.15 answers
                // `GetVideoEncoderConfiguration` with the type's own name
                // (`tt:VideoEncoderConfiguration`), so both are read.
                let own = Self::NAME.strip_prefix("Get").unwrap_or(Self::NAME);
                b.kid("Configuration").or_else(|| b.kid(own)).map($parse).ok_or(Error::Missing("Configuration"))
            }
        }
    };
}

list_op!(
    /// `GetVideoSourceConfigurations`.
    GetVideoSourceConfigurations,
    "GetVideoSourceConfigurationsResponse",
    VideoSourceConfig,
    parse_video_source,
    write_video_source
);
list_op!(
    /// `GetAudioSourceConfigurations`.
    GetAudioSourceConfigurations,
    "GetAudioSourceConfigurationsResponse",
    AudioSourceConfig,
    parse_audio_source,
    write_audio_source
);
list_op!(
    /// `GetVideoEncoderConfigurations`.
    GetVideoEncoderConfigurations,
    "GetVideoEncoderConfigurationsResponse",
    VideoEncoderConfig,
    parse_video_encoder,
    |w, p, l, c| write_video_encoder(w, p, l, MediaVersion::V10, c)
);
list_op!(
    /// `GetAudioEncoderConfigurations`.
    GetAudioEncoderConfigurations,
    "GetAudioEncoderConfigurationsResponse",
    AudioEncoderConfig,
    parse_audio_encoder,
    |w, p, l, c| write_audio_encoder(w, p, l, MediaVersion::V10, c)
);
list_op!(
    /// `GetMetadataConfigurations`.
    GetMetadataConfigurations,
    "GetMetadataConfigurationsResponse",
    MetadataConfig,
    parse_metadata,
    write_metadata
);
single_op!(
    /// `GetVideoSourceConfiguration`.
    GetVideoSourceConfiguration,
    "GetVideoSourceConfigurationResponse",
    VideoSourceConfig,
    parse_video_source,
    write_video_source
);
single_op!(
    /// `GetAudioSourceConfiguration`.
    GetAudioSourceConfiguration,
    "GetAudioSourceConfigurationResponse",
    AudioSourceConfig,
    parse_audio_source,
    write_audio_source
);
single_op!(
    /// `GetVideoEncoderConfiguration`.
    GetVideoEncoderConfiguration,
    "GetVideoEncoderConfigurationResponse",
    VideoEncoderConfig,
    parse_video_encoder,
    |w, p, l, c| write_video_encoder(w, p, l, MediaVersion::V10, c)
);
single_op!(
    /// `GetAudioEncoderConfiguration`.
    GetAudioEncoderConfiguration,
    "GetAudioEncoderConfigurationResponse",
    AudioEncoderConfig,
    parse_audio_encoder,
    |w, p, l, c| write_audio_encoder(w, p, l, MediaVersion::V10, c)
);
