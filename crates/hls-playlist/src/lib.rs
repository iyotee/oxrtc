//! The playlist layer of an HLS source (N-HLS-SRC, stream `hlspl`): bytes of a
//! playlist in, plain data out. No I/O, no clock, no network: the engine
//! (`oxrtc-http-client`) fetches and decides, this crate reads and answers.
//!
//! * [`parse`] reads a body into a [`Playlist`]: a [`Media`] playlist (HSPL1) or
//!   a multivariant [`Master`] (HSPL2), tolerating what encoders write in the
//!   wild and refusing what is not a playlist, within [`Limits`].
//! * [`Attrs`] is the one attribute-list parser; `EXT-X-DEFINE` variables are
//!   substituted in both kinds ([`Context`] carries what a media playlist may
//!   import or query).
//! * [`parse_codecs`] and [`codec_support`] say which codecs of a `CODECS`
//!   list oxrtc carries; [`select`] picks the variant and the audio rendition.
//! * `to_text` of both kinds writes the canonical text that parses back equal.
//!
//! The contract the engine and the later steps rely on is in
//! `docs/ARCHITECTURE.md`, section "HLS playlists".

mod attr;
mod codecs;
mod define;
mod error;
mod limits;
mod master;
mod master_parse;
mod media;
mod media_parse;
mod parse;
mod select;
mod text;
mod time;
mod write;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
#[cfg(test)]
mod fuzzing_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_master;

pub use attr::{Attr, AttrError, Attrs};
pub use codecs::{
    Class, CodecEntry, Family, MAX_CODEC_ENTRIES, MAX_CODEC_TEXT, NO_SUPPORTED_CODEC, Support, codec_support,
    family_of, parse_codecs,
};
pub use define::Context;
pub use error::ParseError;
pub use limits::{
    Limits, MAX_ATTRIBUTES, MAX_DATERANGES, MAX_DEFINES, MAX_EXPANDED_LINE_BYTES, MAX_EXPANDED_TOTAL_BYTES,
    MAX_LINE_BYTES, MAX_MARKERS, MAX_PLAYLIST_BYTES, MAX_SEGMENTS, MAX_VARIANTS,
};
pub use master::{ContentSteering, IframeVariant, Master, Rendition, RenditionType, SessionData, Variant};
pub use media::{
    ByteRange, DateRange, ExtraAttr, Key, KeyMethod, Map, Marker, MarkerKind, Media, PlaylistType, Quirks, Segment,
    Start,
};
pub use parse::{Playlist, parse, parse_in};
pub use select::{BandwidthPref, OptionError, Overrides, SelectError, Selection, VideoPref, backups_of, select};
