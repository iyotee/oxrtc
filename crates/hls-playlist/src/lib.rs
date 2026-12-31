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
//! * [`Window`] merges the reloads of a live playlist: every segment and
//!   part exactly once, restarts, missed segments, delta updates, the query of
//!   the next blocking reload (Low-Latency HLS, HSPL3).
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
mod ll;
mod ll_parse;
mod master;
mod master_parse;
mod media;
mod media_parse;
mod parse;
mod reload;
mod select;
mod tags;
mod text;
mod time;
#[cfg(any(test, feature = "fuzzing"))]
pub mod trace;
mod window;
mod window_types;
mod write;
mod write_ll;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
#[cfg(test)]
mod fuzzing_tests;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing_window;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ll;
#[cfg(test)]
mod tests_master;
#[cfg(test)]
mod tests_traces;
#[cfg(test)]
mod tests_window;

pub use attr::{Attr, AttrError, Attrs};
pub use codecs::{
    Class, CodecEntry, Family, MAX_CODEC_ENTRIES, MAX_CODEC_TEXT, NO_SUPPORTED_CODEC, Support, codec_support,
    family_of, parse_codecs,
};
pub use define::Context;
pub use error::ParseError;
pub use limits::{
    Limits, MAX_ATTRIBUTES, MAX_DATERANGES, MAX_DEFINES, MAX_EXPANDED_LINE_BYTES, MAX_EXPANDED_TOTAL_BYTES,
    MAX_LINE_BYTES, MAX_MARKERS, MAX_PARTS, MAX_PLAYLIST_BYTES, MAX_SEGMENTS, MAX_VARIANTS,
};
pub use ll::{HintKind, OpenSegment, Part, PreloadHint, RenditionReport, ServerControl, Skip};
pub use master::{ContentSteering, IframeVariant, Master, Rendition, RenditionType, SessionData, Variant};
pub use media::{
    ByteRange, DateRange, ExtraAttr, Key, KeyMethod, Map, Marker, MarkerKind, Media, PlaylistType, Quirks, Segment,
    Start,
};
pub use parse::{Playlist, parse, parse_in};
pub use reload::{Position, SkipRequest};
pub use select::{BandwidthPref, OptionError, Overrides, SelectError, Selection, VideoPref, backups_of, select};
pub use window::{MAX_MEDIA_SEQUENCE, MAX_WINDOW_SEGMENTS, Window};
pub use window_types::{Delta, Event, NewPart, NewSegment, WindowError};
