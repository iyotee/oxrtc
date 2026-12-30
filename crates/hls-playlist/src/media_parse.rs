//! The media playlist parser.

use std::sync::Arc;

use crate::attr::{AttrError, Attrs};
use crate::define::{Context, Variables};
use crate::error::ParseError;
use crate::limits::Limits;
use crate::ll::{OpenSegment, Part};
use crate::ll_parse::{self, byte_range, resolve_range};
use crate::media::{ByteRange, Key, Map, Marker, MarkerKind, Media, PlaylistType, Quirks, Segment, Start};
use crate::parse::split_tag;
use crate::tags;
use crate::text::{self, Lines, cut};
use crate::time;

/// The most key formats in force at once.
const MAX_KEY_FORMATS: usize = 8;
/// The longest vendor tag value kept.
const MAX_MARKER_VALUE: usize = 512;
/// The most preload hints kept (the specification allows one of each type).
const MAX_HINTS: usize = 8;

/// The tags of the segment being read, until its URI line.
#[derive(Default)]
struct Pending {
    extinf: Option<(u64, String)>,
    /// `(length, offset when written)`.
    range: Option<(u64, Option<u64>)>,
    discontinuity: bool,
    program_date_time: Option<i64>,
    gap: bool,
    parts: Vec<Part>,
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
    /// The parts read so far, in every segment.
    parts: usize,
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
        parts: 0,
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
            "EXT-X-PART" => self.part_tag(no, value)?,
            "EXT-X-PART-INF" => self.media.part_target_us = ll_parse::part_target(&self.attrs(no, value)?),
            "EXT-X-SERVER-CONTROL" => {
                self.media.server_control = Some(ll_parse::server_control(&self.attrs(no, value)?));
            }
            "EXT-X-PRELOAD-HINT" => {
                if let Some(hint) = ll_parse::preload_hint(&self.attrs(no, value)?, no)?
                    && self.media.preload_hints.len() < MAX_HINTS
                {
                    self.media.preload_hints.push(hint);
                }
            }
            "EXT-X-RENDITION-REPORT" => {
                if let Some(report) = ll_parse::rendition_report(&self.attrs(no, value)?)
                    && self.media.rendition_reports.len() < self.limits.max_variants
                {
                    self.media.rendition_reports.push(report);
                }
            }
            "EXT-X-SKIP" => self.skip_tag(no, value)?,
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
        let key = tags::key_from(&attrs, no)?;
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
        self.media.dateranges.push(tags::daterange(&attrs, no)?);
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

    fn part_tag(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        if self.parts >= self.limits.max_parts {
            return Err(ParseError::Limit { what: "parts", limit: self.limits.max_parts });
        }
        let tag = ll_parse::part(&self.attrs(no, value)?, no)?;
        let byte_range = tag.range.map(|range| {
            // The previous part of this segment, or the last of the one before.
            let previous = self.pending.parts.last().or_else(|| self.media.segments.last()?.parts.last());
            let previous = previous.filter(|p| p.uri == tag.uri).and_then(|p| p.byte_range);
            let (resolved, found) = resolve_range(range, previous);
            if !found {
                self.media.quirks.orphan_byte_ranges += 1;
            }
            resolved
        });
        self.parts += 1;
        self.pending.parts.push(Part {
            uri: tag.uri,
            duration_us: tag.duration_us,
            independent: tag.independent,
            byte_range,
            gap: tag.gap,
        });
        Ok(())
    }

    /// `EXT-X-SKIP` stands where the skipped segments stood: before any other.
    fn skip_tag(&mut self, no: usize, value: &str) -> Result<(), ParseError> {
        if self.media.skip.is_some() || !self.media.segments.is_empty() {
            return Err(ParseError::line(no, "a skip that is not before the segments"));
        }
        let skip = ll_parse::skip(&self.attrs(no, value)?, no)?;
        if skip.segments > self.limits.max_segments as u64 {
            return Err(ParseError::Limit { what: "segments", limit: self.limits.max_segments });
        }
        self.media.skip = Some(skip);
        Ok(())
    }

    /// A URI line: the segment the tags before it describe.
    fn segment(&mut self, uri: &str) -> Result<(), ParseError> {
        let pending = std::mem::take(&mut self.pending);
        let Some((duration_us, title)) = pending.extinf else {
            self.media.quirks.stray_uris += 1;
            return Ok(());
        };
        let skipped = self.media.skip.as_ref().map_or(0, |s| s.segments);
        if (self.media.segments.len() as u64).saturating_add(skipped) >= self.limits.max_segments as u64 {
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
            parts: pending.parts,
        });
        Ok(())
    }

    fn finish(mut self, saw_version: bool) -> Media {
        let pending = std::mem::take(&mut self.pending);
        if !pending.parts.is_empty() {
            self.media.open = Some(OpenSegment {
                parts: pending.parts,
                map: self.map.take(),
                keys: Arc::clone(&self.keys_shared),
                discontinuity: pending.discontinuity,
                program_date_time_us: pending.program_date_time,
                bitrate_kbps: self.bitrate,
                gap: pending.gap,
            });
        }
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
