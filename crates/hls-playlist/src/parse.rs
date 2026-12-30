//! The entry point: what a body is (a media playlist, a multivariant one, or
//! something that is not a playlist), and the tolerance common to both.

use crate::define::Context;
use crate::error::ParseError;
use crate::limits::Limits;
use crate::master::Master;
use crate::media::{Media, Quirks};
use crate::text::{self, Lines};
use crate::{master_parse, media_parse};

/// A playlist of either kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playlist {
    /// Segments.
    Media(Media),
    /// Variants and renditions.
    Master(Master),
}

impl Playlist {
    /// The playlist as a multivariant one: a master is itself, a media
    /// playlist given where a master was expected is a master of one variant
    /// that points back at `own_uri` (so the engine reads it the same way).
    pub fn master_or_single(&self, own_uri: &str) -> Master {
        match self {
            Self::Master(master) => master.clone(),
            Self::Media(_) => Master::single(own_uri),
        }
    }
}

/// Reads a playlist body.
///
/// # Errors
/// [`ParseError`]: not a playlist, a limit hit, or a line that cannot be read.
pub fn parse(data: &[u8], limits: &Limits) -> Result<Playlist, ParseError> {
    parse_in(data, limits, &Context::default())
}

/// Reads a playlist body that may import the variables of its master or read
/// its own URL's query (`EXT-X-DEFINE`).
///
/// # Errors
/// As [`parse`].
pub fn parse_in(data: &[u8], limits: &Limits, ctx: &Context<'_>) -> Result<Playlist, ParseError> {
    let (text, quirks) = prepare(data, limits)?;
    let (mut media_tags, mut master_tags) = (false, false);
    for (_, line) in Lines::new(text) {
        if line.starts_with("#EXTINF") || line.starts_with("#EXT-X-PART:") {
            media_tags = true;
        } else if line.starts_with("#EXT-X-STREAM-INF")
            || line.starts_with("#EXT-X-I-FRAME-STREAM-INF")
            || line.starts_with("#EXT-X-MEDIA:")
        {
            master_tags = true;
        }
        if media_tags && master_tags {
            return Err(ParseError::Mixed);
        }
    }
    if master_tags {
        master_parse::parse(text, limits, ctx, quirks).map(Playlist::Master)
    } else {
        media_parse::parse(text, limits, ctx, quirks).map(Playlist::Media)
    }
}

/// The text of a body once it is known to be a playlist, and the quirks of
/// its framing.
fn prepare<'a>(data: &'a [u8], limits: &Limits) -> Result<(&'a str, Quirks), ParseError> {
    if data.len() > limits.max_bytes {
        return Err(ParseError::TooLarge { limit: limits.max_bytes });
    }
    let (bom, data) = match data.strip_prefix(b"\xEF\xBB\xBF") {
        Some(rest) => (true, rest),
        None => (false, data),
    };
    let head = data.trim_ascii_start();
    if head.is_empty() {
        return Err(ParseError::NotPlaylist("an empty body"));
    }
    if head.first() == Some(&b'<') {
        return Err(ParseError::NotPlaylist("an HTML or XML document"));
    }
    if data.iter().take(512).any(|&b| b == 0) {
        return Err(ParseError::NotPlaylist("binary data"));
    }
    if !head.starts_with(b"#EXTM3U") {
        return Err(ParseError::NotPlaylist("the first line is not #EXTM3U"));
    }
    let text = std::str::from_utf8(data).map_err(|_| ParseError::NotPlaylist("text that is not UTF-8"))?;
    let has_lf = text.contains('\n');
    let quirks = Quirks {
        bom,
        crlf: text.contains("\r\n"),
        cr_only: !has_lf && text.contains('\r'),
        no_final_newline: !text.ends_with('\n') && !text.ends_with('\r'),
        ..Quirks::default()
    };
    Ok((text, quirks))
}

/// A tag line without its `#`, as `(name, value)`: `EXT-X-VERSION:3` is
/// `("EXT-X-VERSION", "3")`.
pub(crate) fn split_tag(body: &str) -> (&str, &str) {
    match body.split_once(':') {
        Some((name, value)) => (text::trim(name), text::trim(value)),
        None => (text::trim(body), ""),
    }
}
