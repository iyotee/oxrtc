//! The engine's only view of a live playlist: [`Window::update`] merges each
//! reload into what was seen before and answers with what is new, each segment
//! and each part exactly once, keyed by media sequence number and part index
//! and never by the URI text (go2rtc finds its place by a byte search for the
//! last URI, which loses it when a URI repeats, and a token in a URL changes
//! the text on every reload).
//!
//! What is new comes as [`Event`]s: parts as they are listed, then the segment
//! once it is whole. A sequence that goes back is a [`Event::Reset`] (the
//! origin restarted), a jump past what was held is [`Event::Missed`], a delta
//! update (`EXT-X-SKIP`) is filled from what is held, or refused when it
//! cannot be.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::limits::{MAX_DATERANGES, MAX_SEGMENTS};
use crate::ll::{OpenSegment, Part, PreloadHint, RenditionReport, ServerControl};
use crate::media::{DateRange, Key, Map, Media, Segment};
use crate::window_types::{Delta, Event, NewPart, NewSegment, WindowError};

/// The most segments a window holds.
pub const MAX_WINDOW_SEGMENTS: usize = MAX_SEGMENTS;
/// A media sequence number above this is refused: a number near `u64::MAX`
/// would make the numbers after it repeat.
pub const MAX_MEDIA_SEQUENCE: u64 = u64::MAX / 2;
/// How many reloads in a row may be older than what was already seen (a stale
/// copy from a cache) before the origin is taken to have restarted.
const MAX_STALE_RUN: u32 = 2;

/// A segment held, with its numbers.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    pub msn: u64,
    pub discontinuity: u64,
    /// Its program date, written or counted on from the one before.
    pub date: Option<i64>,
    pub segment: Segment,
}

/// The playlist as last merged.
#[derive(Debug, Clone, Default)]
pub struct Window {
    pub(crate) held: VecDeque<Held>,
    pub(crate) open: Option<OpenSegment>,
    /// The first segment not yet given whole; none before the first reload.
    pub(crate) next_msn: Option<u64>,
    /// The parts of that segment already given.
    pub(crate) parts_given: u32,
    /// The highest discontinuity sequence number given.
    disc_given: Option<u64>,
    stale_run: u32,
    pub(crate) ended: bool,
    pub(crate) target_us: u64,
    pub(crate) part_target_us: Option<u64>,
    pub(crate) server_control: ServerControl,
    pub(crate) preload_hints: Vec<PreloadHint>,
    rendition_reports: Vec<RenditionReport>,
    dateranges: Vec<DateRange>,
    /// First segment, end, open parts and end mark of the last merge.
    shape: (u64, u64, usize, bool),
}

/// The last element of a URI's path, without its query.
fn file_name(uri: &str) -> &str {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    path.rsplit('/').next().unwrap_or(path)
}

fn parts_count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Each listed segment's program date, counted on from the last one written
/// (RFC 8216 6.3.3), up to a discontinuity that writes none.
fn dates(segments: &[Segment]) -> impl Iterator<Item = Option<i64>> {
    segments.iter().scan(None, |next: &mut Option<i64>, segment| {
        let counted = next.filter(|_| !segment.discontinuity);
        let date = segment.program_date_time_us.or(counted);
        *next = date.and_then(|d| d.checked_add_unsigned(segment.duration_us));
        Some(date)
    })
}

/// The parts of a whole segment add up to it (within rounding).
fn parts_make(segment: &Segment) -> bool {
    let sum = segment.parts.iter().fold(0u64, |s, p| s.saturating_add(p.duration_us));
    let slack = (segment.duration_us / 20).max(50_000);
    !segment.parts.is_empty() && sum.saturating_add(slack) >= segment.duration_us
}

enum Verdict {
    Fresh,
    Stale,
    Reset,
}

impl Window {
    /// An empty window.
    pub fn new() -> Self {
        Self::default()
    }

    /// Merges a reload and answers what is new.
    ///
    /// # Errors
    /// [`WindowError`]: a delta update that cannot be filled, or a playlist
    /// past what a window holds. The window is unchanged, so a full reload
    /// can follow.
    pub fn update(&mut self, media: &Media) -> Result<Delta, WindowError> {
        let skipped = media.skipped();
        let total = skipped.saturating_add(media.segments.len() as u64);
        if total > MAX_WINDOW_SEGMENTS as u64 {
            return Err(WindowError::TooLarge { limit: MAX_WINDOW_SEGMENTS });
        }
        if media.media_sequence > MAX_MEDIA_SEQUENCE {
            return Err(WindowError::Sequence);
        }
        let first = media.media_sequence;
        let end = first + total;
        let open_parts = media.open.as_ref().map_or(0, |o| o.parts.len());
        let reset = match self.judge(media, end, open_parts) {
            Verdict::Fresh => false,
            Verdict::Reset => true,
            Verdict::Stale => {
                self.stale_run += 1;
                return Ok(Delta { events: Vec::new(), changed: false, stale: true });
            }
        };
        if skipped > 0 {
            self.covers(media, first, skipped, reset)?;
        }
        let mut delta = Delta::default();
        if reset {
            self.clear();
            delta.events.push(Event::Reset);
        }
        self.stale_run = 0;
        self.merge(media, first, skipped);
        self.give(media, first, end, &mut delta.events);
        if media.endlist && !self.ended {
            delta.events.push(Event::Ended);
        }
        self.ended = media.endlist;
        let shape = (first, end, open_parts, media.endlist);
        delta.changed = shape != self.shape || !delta.events.is_empty();
        self.shape = shape;
        Ok(delta)
    }

    fn judge(&self, media: &Media, end: u64, open_parts: usize) -> Verdict {
        let Some(old_end) = self.next_msn else { return Verdict::Fresh };
        let behind = end < old_end || (end == old_end && parts_count(open_parts) < self.parts_given);
        if behind {
            if self.stale_run < MAX_STALE_RUN && self.same_where_both(media) { Verdict::Stale } else { Verdict::Reset }
        } else if self.restarted(media) {
            Verdict::Reset
        } else {
            Verdict::Fresh
        }
    }

    pub(crate) fn held_at(&self, msn: u64) -> Option<&Held> {
        let first = self.held.front()?.msn;
        self.held.get(usize::try_from(msn.checked_sub(first)?).ok()?)
    }

    /// The listed segments of `media` that are also held, with how far apart
    /// their program dates are when both have one.
    fn overlap<'a>(&'a self, media: &'a Media) -> impl Iterator<Item = (&'a Segment, &'a Segment, u64)> {
        media.segments.iter().zip(dates(&media.segments)).enumerate().filter_map(|(i, (new, date))| {
            let held = self.held_at(media.sequence_of(i))?;
            let apart = date.zip(held.date).map_or(0, |(a, b)| a.abs_diff(b));
            Some((new, &held.segment, apart))
        })
    }

    /// The most two copies of one segment's date differ by.
    fn date_tolerance(&self) -> u64 {
        self.target_us.max(1_000_000)
    }

    /// Every segment both know is the same one: an older copy of this stream.
    fn same_where_both(&self, media: &Media) -> bool {
        // What a delta update skips is taken for the same only when it is held.
        let mut any = media.skipped() > 0 && self.held_at(media.media_sequence).is_some();
        for (new, old, apart) in self.overlap(media) {
            any = true;
            if file_name(&new.uri) != file_name(&old.uri)
                || new.duration_us != old.duration_us
                || apart > self.date_tolerance()
            {
                return false;
            }
        }
        any
    }

    /// The same numbers name other media: the program dates moved, or every
    /// name and some duration changed.
    fn restarted(&self, media: &Media) -> bool {
        let (mut any, mut names_differ, mut durations_differ) = (false, true, false);
        for (new, old, apart) in self.overlap(media) {
            if apart > self.date_tolerance() {
                return true;
            }
            any = true;
            names_differ &= file_name(&new.uri) != file_name(&old.uri);
            durations_differ |= new.duration_us != old.duration_us;
        }
        any && names_differ && durations_differ
    }

    /// Whether every segment a delta update skips is held.
    fn covers(&self, media: &Media, first: u64, skipped: u64, reset: bool) -> Result<(), WindowError> {
        let held = match (self.held.front(), self.next_msn) {
            (Some(front), Some(end)) if !reset => {
                let from = first.max(front.msn);
                let to = first.saturating_add(skipped).min(end);
                to.saturating_sub(from)
            }
            _ => 0,
        };
        if held < skipped {
            return Err(WindowError::CannotCover { first_msn: first, missing: skipped - held });
        }
        if media.quirks.orphan_byte_ranges > 0 {
            return Err(WindowError::DeltaRange);
        }
        Ok(())
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    /// The held segments become those of `media`: the skipped ones kept, the
    /// listed ones added with what is in force where a delta did not say it.
    fn merge(&mut self, media: &Media, first: u64, skipped: u64) {
        let mut old = std::mem::take(&mut self.held);
        let mut held = VecDeque::with_capacity(media.segments.len());
        if skipped > 0 {
            while old.front().is_some_and(|h| h.msn < first) {
                old.pop_front();
            }
            old.truncate(usize::try_from(skipped).unwrap_or(usize::MAX));
            held = old;
        }
        let inherited = held.back().map(|h| h.segment.clone());
        let mut after = held.back().and_then(|h| h.date?.checked_add_unsigned(h.segment.duration_us));
        let mut discontinuity = held.back().map_or(media.discontinuity_sequence, |h| h.discontinuity);
        for (i, (listed, date)) in media.segments.iter().zip(dates(&media.segments)).enumerate() {
            let mut segment = listed.clone();
            if let Some(before) = &inherited {
                segment.map = segment.map.or_else(|| before.map.clone());
                if segment.keys.is_empty() {
                    segment.keys = Arc::clone(&before.keys);
                }
                segment.bitrate_kbps = segment.bitrate_kbps.or(before.bitrate_kbps);
            }
            discontinuity = discontinuity.saturating_add(u64::from(segment.discontinuity));
            let date = date.or_else(|| after.filter(|_| !segment.discontinuity));
            after = date.and_then(|d| d.checked_add_unsigned(segment.duration_us));
            held.push_back(Held { msn: media.sequence_of(i), discontinuity, date, segment });
        }
        self.open = media.open.clone().map(|mut open| {
            if let Some(last) = held.back() {
                open.map = open.map.or_else(|| last.segment.map.clone());
                if open.keys.is_empty() {
                    open.keys = Arc::clone(&last.segment.keys);
                }
            }
            open
        });
        self.held = held;
        self.describe(media);
    }

    /// What the playlist says about itself.
    fn describe(&mut self, media: &Media) {
        let longest = media.segments.iter().map(|s| s.duration_us).max().unwrap_or(0);
        self.target_us = media
            .target_duration
            .map_or_else(|| longest.div_ceil(1_000_000).saturating_mul(1_000_000), |t| t.saturating_mul(1_000_000));
        self.part_target_us = media.part_target_us;
        self.server_control = media.server_control.unwrap_or_default();
        self.preload_hints = media.preload_hints.clone();
        self.rendition_reports = media.rendition_reports.clone();
        match &media.skip {
            // A delta update lists the date ranges added since, and may name
            // those removed.
            Some(skip) => {
                self.dateranges.retain(|d| !skip.recently_removed.contains(&d.id));
                for range in &media.dateranges {
                    match self.dateranges.iter_mut().find(|d| d.id == range.id) {
                        Some(held) => *held = range.clone(),
                        None => self.dateranges.push(range.clone()),
                    }
                }
                let over = self.dateranges.len().saturating_sub(MAX_DATERANGES);
                self.dateranges.drain(..over);
            }
            None => self.dateranges = media.dateranges.clone(),
        }
    }

    fn discontinuity(&mut self, msn: u64, sequence: u64, tagged: bool, events: &mut Vec<Event>) {
        // A sequence number that rose without a tag here: the break was in a
        // segment that was missed.
        let rose = self.disc_given.is_some_and(|given| sequence > given);
        let new = self.disc_given.is_none_or(|given| sequence != given);
        if rose || (tagged && new) {
            events.push(Event::Discontinuity { msn, sequence });
        }
        self.disc_given = Some(self.disc_given.map_or(sequence, |g| g.max(sequence)));
    }

    /// Appends the events for what was not given before.
    fn give(&mut self, media: &Media, first: u64, end: u64, events: &mut Vec<Event>) {
        let mut cursor = self.next_msn.unwrap_or(first);
        if first > cursor {
            events.push(Event::Missed(first - cursor));
            cursor = first;
            self.parts_given = 0;
        }
        let skip = self.held.front().map_or(0, |h| usize::try_from(cursor.saturating_sub(h.msn)).unwrap_or(usize::MAX));
        // Out of `self` while it is walked: `discontinuity` needs `&mut self`.
        let held = std::mem::take(&mut self.held);
        for Held { msn, discontinuity, segment, .. } in held.iter().skip(skip) {
            let (msn, sequence) = (*msn, *discontinuity);
            self.discontinuity(msn, sequence, segment.discontinuity, events);
            let given = std::mem::take(&mut self.parts_given);
            give_parts(events, msn, sequence, &segment.parts, given, &segment.map, &segment.keys);
            events.push(Event::Segment(NewSegment {
                msn,
                discontinuity_sequence: sequence,
                parts_given: given.max(parts_count(segment.parts.len())),
                complete_in_parts: parts_make(segment),
                segment: segment.clone(),
            }));
        }
        let last = held.back().map_or(media.discontinuity_sequence, |h| h.discontinuity);
        self.held = held;
        if let Some(open) = self.open.take() {
            let sequence = last.saturating_add(u64::from(open.discontinuity));
            self.discontinuity(end, sequence, open.discontinuity, events);
            give_parts(events, end, sequence, &open.parts, self.parts_given, &open.map, &open.keys);
            self.parts_given = self.parts_given.max(parts_count(open.parts.len()));
            self.open = Some(open);
        }
        self.next_msn = Some(end);
    }

    /// The media sequence number of the first segment held.
    pub fn first_msn(&self) -> Option<u64> {
        self.held.front().map(|h| h.msn).or(self.next_msn)
    }

    /// The number the segment after the last whole one will have.
    pub fn end_msn(&self) -> Option<u64> {
        self.next_msn
    }

    /// How many whole segments are held.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether no whole segment is held.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// `EXT-X-ENDLIST` was read.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The target duration in microseconds (the longest segment, rounded up,
    /// when the playlist gave none).
    pub fn target_duration_us(&self) -> u64 {
        self.target_us
    }

    /// `PART-TARGET`: the playlist has parts.
    pub fn part_target_us(&self) -> Option<u64> {
        self.part_target_us
    }

    /// `EXT-X-SERVER-CONTROL` (all off when there is none).
    pub fn server_control(&self) -> ServerControl {
        self.server_control
    }

    /// The preload hints of the last reload.
    pub fn preload_hints(&self) -> &[PreloadHint] {
        &self.preload_hints
    }

    /// The rendition reports of the last reload.
    pub fn rendition_reports(&self) -> &[RenditionReport] {
        &self.rendition_reports
    }

    /// The date ranges in force, delta updates merged.
    pub fn dateranges(&self) -> &[DateRange] {
        &self.dateranges
    }
}

fn give_parts(
    events: &mut Vec<Event>,
    msn: u64,
    sequence: u64,
    parts: &[Part],
    given: u32,
    map: &Option<Arc<Map>>,
    keys: &Arc<[Key]>,
) {
    for (index, part) in (0u32..).zip(parts).skip(given as usize) {
        events.push(Event::Part(NewPart {
            msn,
            index,
            part: part.clone(),
            map: map.clone(),
            keys: Arc::clone(keys),
            discontinuity_sequence: sequence,
        }));
    }
}
