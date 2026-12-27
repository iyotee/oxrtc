//! Media2 (ver20) configuration messages (F18 OVA3): the video source,
//! video encoder, audio source, audio encoder and metadata configurations.
//! Media2 has one call per kind, taking an optional `ConfigurationToken` and
//! `ProfileToken` (both absent: every configuration of the kind). Its
//! options are in [`crate::media_opt::v20`].

use crate::config::{
    AudioSourceConfig, MetadataConfig, VideoSourceConfig, parse_audio_source, parse_metadata, parse_video_source,
    write_audio_source, write_metadata, write_video_source,
};
use crate::encoder::{
    AudioEncoderConfig, MediaVersion, VideoEncoderConfig, parse_audio_encoder, parse_video_encoder,
    write_audio_encoder, write_video_encoder,
};
use crate::media_opt::OptionsQuery;
use crate::op::{Operation, body, expect_request, expect_response};
use crate::tree::Node;
use crate::value::{Error, MAX_CONFIGS, NodeExt, limited};
use crate::writer::ns;

/// The request of the Media2 list calls: the same two optional tokens as
/// the options calls ask with.
pub type ConfigQuery = OptionsQuery;

/// Declares one Media2 `Get...Configurations` operation.
macro_rules! list_op {
    ($(#[$doc:meta])* $name:ident, $ty:ty, $parse:expr, $write:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TR2;
            const NAME: &'static str = stringify!($name);
            type Request = ConfigQuery;
            type Response = Vec<$ty>;

            fn build_request(q: &ConfigQuery) -> String {
                body(Self::NS, Self::NAME, |w, p| {
                    if let Some(t) = &q.config_token {
                        w.element(p, "ConfigurationToken", &[], t);
                    }
                    if let Some(t) = &q.profile_token {
                        w.element(p, "ProfileToken", &[], t);
                    }
                })
            }

            fn parse_request(b: &Node) -> Result<ConfigQuery, Error> {
                expect_request::<Self>(b)?;
                Ok(ConfigQuery {
                    config_token: b.kid_text("ConfigurationToken").map(str::to_string),
                    profile_token: b.kid_text("ProfileToken").map(str::to_string),
                })
            }

            fn build_response(r: &Vec<$ty>) -> String {
                body(Self::NS, concat!(stringify!($name), "Response"), |w, p| {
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

list_op!(
    /// `GetVideoSourceConfigurations`.
    GetVideoSourceConfigurations,
    VideoSourceConfig,
    parse_video_source,
    write_video_source
);
list_op!(
    /// `GetAudioSourceConfigurations`.
    GetAudioSourceConfigurations,
    AudioSourceConfig,
    parse_audio_source,
    write_audio_source
);
list_op!(
    /// `GetVideoEncoderConfigurations`.
    GetVideoEncoderConfigurations,
    VideoEncoderConfig,
    parse_video_encoder,
    |w, p, l, c| write_video_encoder(w, p, l, MediaVersion::V20, c)
);
list_op!(
    /// `GetAudioEncoderConfigurations`.
    GetAudioEncoderConfigurations,
    AudioEncoderConfig,
    parse_audio_encoder,
    |w, p, l, c| write_audio_encoder(w, p, l, MediaVersion::V20, c)
);
list_op!(
    /// `GetMetadataConfigurations`.
    GetMetadataConfigurations,
    MetadataConfig,
    parse_metadata,
    write_metadata
);
