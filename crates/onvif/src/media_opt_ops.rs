//! The `Get...ConfigurationOptions` operations of Media and Media2 (F18
//! OVA3), over the option models of [`crate::media_opt`], which re-exports
//! them (`media_opt::GetVideoEncoderConfigurationOptions`, and Media2's in
//! `media_opt::v20`).

use crate::encoder::MediaVersion;
use crate::media_opt::*;
use crate::op::{Operation, body, expect_request, expect_response};
use crate::tree::Node;
use crate::value::{Error, NodeExt};
use crate::writer::{Writer, ns};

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
