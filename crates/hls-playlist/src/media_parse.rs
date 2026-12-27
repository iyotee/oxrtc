//! The media playlist parser.

use std::sync::Arc;

use crate::attr::{AttrError, Attrs};
use crate::define::{Context, Variables};
use crate::error::ParseError;
use crate::limits::Limits;
use crate::media::{
    ByteRange, DateRange, ExtraAttr, Key, KeyMethod, Map, Marker, MarkerKind, Media, PlaylistType, Quirks, Segment,
    Start,
};
use crate::parse::split_tag;
use crate::text::{self, Lines};
use crate::time;

/// The most key formats in force at once.
const MAX_KEY_FORMATS: usize = 8;
/// The longest vendor tag value kept.
const MAX_MARKER_VALUE: usize = 512;
/// The longest method name kept when it is not one of the four.
const MAX_METHOD_NAME: usize = 32;

/// The tags of the segment being read, until its URI line.
#[derive(Default)]
struct Pending {
    extinf: Option<(u64, String)>,
    /// `(length, offset when written)`.
    range: Option<(u64, Option<u64>)>,
    discontinuity: bool,
    program_date_time: Option<i64>,
    gap: bool,
}

struct State<'l> {
    media: Media,
    limits: &'l Limits,
    vars: Variables,
    pending: Pending,
    map: Option<Arc<Map>>,
    keys: Vec<Key>,
    keys_shared: Arc<[Key]>,
    bitrate: Option<u64>,
    saw_media_sequence: bool,
}

pub(crate) fn parse(text: &str, limits: &Limits, ctx: &Context<'_>, quirks: Quirks) -> Result<Media, ParseError> {
    let mut state = State {
        media: Media { quirks, ..Media::default() },
        limits,
        vars: Variables::default(),
        pending: Pending::default(),
        map: None,
        keys: Vec::new(),
        keys_shared: Arc::from(Vec::new()),
        bitrate: None,
        saw_media_sequence: false,
    };
    let mut saw_version = false;
    for (no, raw) in Lines::new(text) {
        if raw.is_empty() {
            continue;
        }
        if raw.len() > limits.max_line {
            return Err(ParseError::line(no, "a line that is too long"));
        }
        if let Some(rest) = raw.strip_prefix("#EXT-X-DEFINE:") {
            let attrs = Attrs::parse(rest, limits.max_attributes).map_err(|e| ParseError::line(no, e.reason()))?;
            state.vars.define(&attrs, ctx, limits, no)?;
            continue;
        }
        let line = state.vars.substitute(raw, limits, no)?;
        match line.strip_prefix('#') {
            Some(body) if body.starts_with("EXT") => {
                let (name, value) = split_tag(body);
                saw_version |= name == "EXT-X-VERSION";
                state.tag(no, name, value)?;
            }
            Some(_) => {}
            None => state.segment(&line)?,
        }
    }
    Ok(state.finish(saw_version))
}

/// `n` or `n@o`.
fn byte_range(value: &str) -> Option<(u64, Option<u64>)> {
    match value.split_once('@') {
        Some((n, o)) => Some((text::uint(n)?, Some(text::uint(o)?))),
        None => Some((text::uint(value)?, None)),
    }
}

pub(crate) fn cut(value: &str, max: usize) -> String {
    let mut end = value.len().min(max);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.get(..end).unwrap_or("").to_owned()
}

/// The key an `EXT-X-KEY` or `EXT-X-SESSION-KEY` describes.
pub(crate) fn key_from(attrs: &Attrs<'_>, no: usize) -> Result<Key, ParseError> {
    let method = match attrs.str("METHOD").ok_or(ParseError::line(no, "a key without a method"))? {
        "NONE" => KeyMethod::None,
        "AES-128" => KeyMethod::Aes128,
        "SAMPLE-AES" => KeyMethod::SampleAes,
        "SAMPLE-AES-CTR" => KeyMethod::SampleAesCtr,
        other => KeyMethod::Other(cut(other, MAX_METHOD_NAME)),
    };
    let iv = match attrs.get("IV") {
        Some(iv) => {
            let bytes = iv.as_hex().filter(|b| b.len() <= 16).ok_or(ParseError::line(no, "an unreadable IV"))?;
            let mut padded = [0u8; 16];
            let skip = 16 - bytes.len();
            for (slot, byte) in padded.iter_mut().skip(skip).zip(&bytes) {
                *slot = *byte;
            }
            Some(padded)
        }
        None => None,
    };
    Ok(Key {
        method,
        uri: attrs.str("URI").map(str::to_owned),
        iv,
        key_format: attrs.str("KEYFORMAT").map(str::to_owned),
        key_format_versions: attrs.str("KEYFORMATVERSIONS").map(str::to_owned),
    })
}

impl State<'_> {
    fn attrs<'a>(&self, no: usize, value: &'a str) -> Result<Attrs<'a>, ParseError> {
        Attrs::parse(value, self.limits.max_attributes).map_err(|e: AttrError| ParseError::line(no, e.reason()))
    }

    fn tag(&mut self, no: usize, name: &str, value: &str) -> Result<(), ParseError> {
        match name {
            "EXTINF" => self.extinf(no, value)?,
            "EXT-X-BYTERANGE" => {
                self.pending.range = Some(byte_range(value).ok_or(ParseError::line(no, "an unreadable byte range"))?);
            }
            "EXT-X-DISCONTINUITY" => self.pending.discontinuity = true,
            "EXT-X-GAP" => self.pending.gap = true,
            "EXT-X-PROGRAM-DATE-TIME" => match time::parse(value) {
                Some(us) => self.pending.program_date_time = Some(us),
                None => self.media.quirks.bad_dates += 1,
            },
            "EXT-X-MAP" => self.map_tag(no, value)?,
            "EXT-X-KEY" => self.key_tag(no, value)?,
            "EXT-X-BITRATE" => self.bitrate = text::uint(value).or(self.bitrate),
            "EXT-X-VERSION" => self.media.version = text::uint(value).and_then(|v| u8::try_from(v).ok()),
            "EXT-X-TARGETDURATION" => {
                self.media.target_duration =
                    text::uint(value).or_else(|| text::decimal_micros(value).map(|us| us.div_ceil(1_000_000)));
            }
            "EXT-X-MEDIA-SEQUENCE" => {
                self.saw_media_sequence = true;
                self.media.media_sequence = text::uint(value).unwrap_or(0);
            }
            "EXT-X-DISCONTINUITY-SEQUENCE" => self.media.discontinuity_sequence = text::uint(value).unwrap_or(0),
            "EXT-X-PLAYLIST-TYPE" => {
                self.media.playlist_type = match value {
                    "VOD" => Some(PlaylistType::Vod),
                    "EVENT" => Some(PlaylistType::Event),
                    _ => None,
                };
            }
            "EXT-X-ENDLIST" => self.media.endlist = true,
            "EXT-X-INDEPENDENT-SEGMENTS" => self.media.independent_segments = true,
            "EXT-X-I-FRAMES-ONLY" => self.media.iframes_only = true,
            "EXT-X-START" => {
                let attrs = self.attrs(no, value)?;
                if let Some(offset) = attrs.str("TIME-OFFSET").and_then(text::signed_micros) {
                    self.media.start = Some(Start { time_offset_us: offset, precise: attrs.yes("PRECISE") });
                }
            }
            "EXT-X-DATERANGE" => self.daterange(no, value)?,
            "EXT-X-TWITCH-PREFETCH" => self.marker(MarkerKind::TwitchPrefetch, value)?,
            "EXT-X-CUE-OUT" => self.marker(MarkerKind::CueOut, value)?,
            "EXT-X-CUE-OUT-CONT" => self.marker(MarkerKind::CueOutCont, value)?,
            "EXT-X-CUE-IN" => self.marker(MarkerKind::CueIn, value)?,
            "EXT-OATCLS-SCTE35" => self.marker(MarkerKind::Scte35, value)?,
            // Unknown tags are ignored (RFC 8216 4.1).
            _ => {}
        }
        Ok(())
    }

    fn extinf(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        if value.contains("tvg-") || value.contains("group-title") {
            return Err(ParseError::ChannelList);
        }
        let (duration, title) = match value.split_once(',') {
            Some((d, t)) => (d, Some(text::trim(t))),
            None => (value, None),
        };
        let token = duration.split_ascii_whitespace().next().unwrap_or("");
        let micros = if token.starts_with('-') {
            0
        } else {
            text::decimal_micros(token).ok_or(ParseError::line(no, "an unreadable EXTINF duration"))?
        };
        if micros == 0 {
            self.media.quirks.zero_duration += 1;
        }
        if title.is_none() {
            self.media.quirks.extinf_without_comma += 1;
        }
        self.pending.extinf = Some((micros, title.unwrap_or("").to_owned()));
        Ok(())
    }

    fn map_tag(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        let attrs = self.attrs(no, value)?;
        let uri = attrs.str("URI").ok_or(ParseError::line(no, "an EXT-X-MAP without a URI"))?;
        let byte_range = match attrs.str("BYTERANGE") {
            Some(text) => {
                let (length, offset) = byte_range(text).ok_or(ParseError::line(no, "an unreadable byte range"))?;
                Some(ByteRange { length, offset: offset.unwrap_or(0) })
            }
            None => None,
        };
        self.map = Some(Arc::new(Map { uri: uri.to_owned(), byte_range }));
        Ok(())
    }

    fn key_tag(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        let attrs = self.attrs(no, value)?;
        let key = key_from(&attrs, no)?;
        match self.keys.iter().position(|k| k.format() == key.format()) {
            Some(at) => {
                if let Some(slot) = self.keys.get_mut(at) {
                    *slot = key;
                }
            }
            None if self.keys.len() >= MAX_KEY_FORMATS => {
                return Err(ParseError::Limit { what: "key formats in force", limit: MAX_KEY_FORMATS });
            }
            None => self.keys.push(key),
        }
        self.keys.sort_by(|a, b| a.format().cmp(b.format()));
        self.keys_shared = Arc::from(self.keys.clone());
        Ok(())
    }

    fn daterange(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        if self.media.dateranges.len() >= self.limits.max_dateranges {
            return Err(ParseError::Limit { what: "date ranges", limit: self.limits.max_dateranges });
        }
        let attrs = self.attrs(no, value)?;
        let (Some(id), Some(start)) = (attrs.str("ID"), attrs.str("START-DATE")) else {
            return Err(ParseError::line(no, "a date range without an ID and a START-DATE"));
        };
        let own = |name: &str| attrs.str(name).map(str::to_owned);
        let mut range = DateRange {
            id: id.to_owned(),
            class: own("CLASS"),
            start_date: start.to_owned(),
            start_us: time::parse(start),
            end_date: own("END-DATE"),
            duration_us: attrs.get("DURATION").and_then(|a| a.as_micros()),
            planned_duration_us: attrs.get("PLANNED-DURATION").and_then(|a| a.as_micros()),
            cue: own("CUE"),
            scte35_cmd: own("SCTE35-CMD"),
            scte35_out: own("SCTE35-OUT"),
            scte35_in: own("SCTE35-IN"),
            end_on_next: attrs.yes("END-ON-NEXT"),
            extra: Vec::new(),
        };
        const KNOWN: [&str; 11] = [
            "ID",
            "CLASS",
            "START-DATE",
            "END-DATE",
            "DURATION",
            "PLANNED-DURATION",
            "CUE",
            "SCTE35-CMD",
            "SCTE35-OUT",
            "SCTE35-IN",
            "END-ON-NEXT",
        ];
        for attr in &attrs {
            if !KNOWN.iter().any(|k| attr.name.eq_ignore_ascii_case(k)) {
                range.extra.push(ExtraAttr {
                    name: attr.name.to_owned(),
                    value: attr.value.to_owned(),
                    quoted: attr.quoted,
                });
            }
        }
        self.media.dateranges.push(range);
        Ok(())
    }

    fn marker(&mut self, kind: MarkerKind, value: &str) -> Result<(), ParseError> {
        if self.media.markers.len() >= self.limits.max_markers {
            return Err(ParseError::Limit { what: "vendor markers", limit: self.limits.max_markers });
        }
        self.media.markers.push(Marker {
            kind,
            before_segment: self.media.segments.len(),
            value: cut(value, MAX_MARKER_VALUE),
        });
        Ok(())
    }

    /// A URI line: the segment the tags before it describe.
    fn segment(&mut self, uri: &str) -> Result<(), ParseError> {
        let pending = std::mem::take(&mut self.pending);
        let Some((duration_us, title)) = pending.extinf else {
            self.media.quirks.stray_uris += 1;
            return Ok(());
        };
        if self.media.segments.len() >= self.limits.max_segments {
            return Err(ParseError::Limit { what: "segments", limit: self.limits.max_segments });
        }
        let range = match pending.range {
            Some((length, Some(offset))) => Some(ByteRange { length, offset }),
            Some((length, None)) => {
                let after = self
                    .media
                    .segments
                    .last()
                    .filter(|prev| prev.uri == uri)
                    .and_then(|prev| prev.byte_range)
                    .map(|r| r.offset.saturating_add(r.length));
                if after.is_none() {
                    self.media.quirks.orphan_byte_ranges += 1;
                }
                Some(ByteRange { length, offset: after.unwrap_or(0) })
            }
            None => None,
        };
        self.media.segments.push(Segment {
            uri: uri.to_owned(),
            duration_us,
            title,
            byte_range: range,
            map: self.map.clone(),
            keys: Arc::clone(&self.keys_shared),
            discontinuity: pending.discontinuity,
            program_date_time_us: pending.program_date_time,
            gap: pending.gap,
            bitrate_kbps: self.bitrate,
            over_target: false,
        });
        Ok(())
    }

    fn finish(mut self, saw_version: bool) -> Media {
        let quirks = &mut self.media.quirks;
        quirks.no_version = !saw_version;
        quirks.no_media_sequence = !self.saw_media_sequence;
        quirks.no_target_duration = self.media.target_duration.is_none();
        if let Some(target) = self.media.target_duration {
            let target_us = target.saturating_mul(1_000_000);
            for segment in &mut self.media.segments {
                let rounded = segment.duration_us.saturating_add(500_000) / 1_000_000;
                if rounded > target {
                    segment.over_target = true;
                    quirks.over_target += 1;
                }
                if segment.duration_us > target_us.saturating_add(target_us / 2) {
                    quirks.over_one_and_a_half += 1;
                }
            }
        }
        self.media
    }
}
