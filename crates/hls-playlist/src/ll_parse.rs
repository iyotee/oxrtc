//! Reading the attribute lists of the Low-Latency HLS tags.

use crate::attr::Attrs;
use crate::error::ParseError;
use crate::ll::{HintKind, PreloadHint, RenditionReport, ServerControl, Skip};
use crate::media::ByteRange;
use crate::text;

/// The most ids one `RECENTLY-REMOVED-DATERANGES` keeps.
const MAX_REMOVED: usize = 1000;

/// What an `EXT-X-PART` says, before its byte range's offset is resolved.
pub(crate) struct PartTag {
    pub uri: String,
    pub duration_us: u64,
    pub independent: bool,
    /// `(length, offset when written)`.
    pub range: Option<(u64, Option<u64>)>,
    pub gap: bool,
}

/// `n` or `n@o`.
pub(crate) fn byte_range(value: &str) -> Option<(u64, Option<u64>)> {
    match value.split_once('@') {
        Some((n, o)) => Some((text::uint(n)?, Some(text::uint(o)?))),
        None => Some((text::uint(value)?, None)),
    }
}

/// The range of an `EXT-X-PART` once its offset is known: written, or the byte
/// after the previous range of the same resource (`previous`); false in the
/// second place when there was none to follow (0).
pub(crate) fn resolve_range(range: (u64, Option<u64>), previous: Option<ByteRange>) -> (ByteRange, bool) {
    let (length, offset) = range;
    let after = previous.map(|r| r.offset.saturating_add(r.length));
    let found = offset.is_some() || after.is_some();
    (ByteRange { length, offset: offset.or(after).unwrap_or(0) }, found)
}

pub(crate) fn part(attrs: &Attrs<'_>, no: usize) -> Result<PartTag, ParseError> {
    let uri = attrs.str("URI").filter(|u| !u.is_empty()).ok_or(ParseError::line(no, "a part without a URI"))?;
    let duration_us =
        attrs.get("DURATION").and_then(|a| a.as_micros()).ok_or(ParseError::line(no, "a part without a duration"))?;
    let range = match attrs.str("BYTERANGE") {
        Some(value) => Some(byte_range(value).ok_or(ParseError::line(no, "an unreadable byte range"))?),
        None => None,
    };
    Ok(PartTag {
        uri: uri.to_owned(),
        duration_us,
        independent: attrs.yes("INDEPENDENT"),
        range,
        gap: attrs.yes("GAP"),
    })
}

/// `None` for a hint of a type this reader does not know: it is ignored.
pub(crate) fn preload_hint(attrs: &Attrs<'_>, no: usize) -> Result<Option<PreloadHint>, ParseError> {
    let kind = match attrs.str("TYPE") {
        Some("PART") => HintKind::Part,
        Some("MAP") => HintKind::Map,
        _ => return Ok(None),
    };
    let uri = attrs.str("URI").filter(|u| !u.is_empty()).ok_or(ParseError::line(no, "a preload hint without a URI"))?;
    let length = attrs.u64("BYTERANGE-LENGTH");
    let start = attrs.u64("BYTERANGE-START").or(length.map(|_| 0));
    Ok(Some(PreloadHint { kind, uri: uri.to_owned(), start, length }))
}

/// `None` for a report that names no playlist or no position.
pub(crate) fn rendition_report(attrs: &Attrs<'_>) -> Option<RenditionReport> {
    Some(RenditionReport {
        uri: attrs.str("URI").filter(|u| !u.is_empty())?.to_owned(),
        last_msn: attrs.u64("LAST-MSN")?,
        last_part: attrs.u64("LAST-PART"),
    })
}

pub(crate) fn server_control(attrs: &Attrs<'_>) -> ServerControl {
    let micros = |name: &str| attrs.get(name).and_then(|a| a.as_micros());
    ServerControl {
        can_block_reload: attrs.yes("CAN-BLOCK-RELOAD"),
        can_skip_until_us: micros("CAN-SKIP-UNTIL"),
        can_skip_dateranges: attrs.yes("CAN-SKIP-DATERANGES"),
        hold_back_us: micros("HOLD-BACK"),
        part_hold_back_us: micros("PART-HOLD-BACK"),
    }
}

pub(crate) fn skip(attrs: &Attrs<'_>, no: usize) -> Result<Skip, ParseError> {
    let segments = attrs.u64("SKIPPED-SEGMENTS").ok_or(ParseError::line(no, "a skip with no count"))?;
    let recently_removed = attrs
        .str("RECENTLY-REMOVED-DATERANGES")
        .map(|ids| ids.split('\t').filter(|id| !id.is_empty()).take(MAX_REMOVED).map(str::to_owned).collect())
        .unwrap_or_default();
    Ok(Skip { segments, recently_removed })
}

/// `PART-TARGET` of `EXT-X-PART-INF`.
pub(crate) fn part_target(attrs: &Attrs<'_>) -> Option<u64> {
    attrs.get("PART-TARGET").and_then(|a| a.as_micros()).filter(|&us| us > 0)
}
