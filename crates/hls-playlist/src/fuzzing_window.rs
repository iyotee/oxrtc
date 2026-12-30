//! The harness of the `hls_window` fuzz target (`fuzz/`) and of its property
//! test: a sequence of reloads with sequence jumps, restarts, skips, parts and
//! ends, built from the input (and the input's pieces read as playlists), fed
//! to a [`Window`]. Returns an error naming the invariant that broke; a panic
//! is a defect by itself.

use std::sync::Arc;

use crate::{
    Event, Limits, MAX_WINDOW_SEGMENTS, Media, OpenSegment, Part, Playlist, Segment, ServerControl, Skip, Window, parse,
};

/// The reloads of one run, at most.
const MAX_RELOADS: usize = 64;

struct Bytes<'a>(std::slice::Iter<'a, u8>);

impl Bytes<'_> {
    fn next(&mut self) -> Option<u8> {
        self.0.next().copied()
    }

    fn or_zero(&mut self) -> u8 {
        self.next().unwrap_or(0)
    }
}

fn part(msn: u64, index: u32, flags: u8) -> Part {
    Part {
        uri: format!("p{msn}.{index}"),
        duration_us: 500_000,
        independent: index == 0 || flags & 1 != 0,
        byte_range: None,
        gap: flags & 0x80 != 0,
    }
}

fn segment(msn: u64, flags: u8, parts: u32) -> Segment {
    Segment {
        uri: if flags & 4 != 0 { "same.ts".to_owned() } else { format!("s{msn}.ts") },
        duration_us: if flags & 8 != 0 { 1_500_000 } else { 2_000_000 },
        title: String::new(),
        byte_range: None,
        map: None,
        keys: Arc::from(Vec::new()),
        discontinuity: flags & 2 != 0,
        program_date_time_us: (flags & 16 != 0).then(|| i64::try_from(msn % 1_000_000).unwrap_or(0) * 2_000_000),
        gap: flags & 0x80 != 0,
        bitrate_kbps: None,
        over_target: false,
        parts: (0..parts).map(|i| part(msn, i, flags)).collect(),
    }
}

/// The next playlist of a run: the origin moves on, jumps, restarts, skips.
fn reload(bytes: &mut Bytes<'_>, first: &mut u64, count: &mut u64) -> Option<Media> {
    let op = bytes.next()?;
    let amount = u64::from(bytes.or_zero());
    match op % 8 {
        0 => *first = first.saturating_add(amount % 4),
        1 => *count = amount % 12,
        2 => *first = first.saturating_sub(amount % 8),
        3 => *first = first.saturating_add(amount.saturating_mul(1000)),
        4 => *first = 0,
        5 => *first = u64::MAX - amount,
        _ => *count = (*count + 1) % 12,
    }
    let flags = bytes.or_zero();
    let shape = bytes.or_zero();
    let listed_parts = u32::from(shape >> 4) % 5;
    let open_parts = u32::from(shape & 0x0f) % 6;
    let skipped = if shape & 0x10 != 0 { u64::from(bytes.or_zero()) % 14 } else { 0 };
    let segments = (0..count.saturating_sub(skipped))
        .map(|i| {
            let msn = first.saturating_add(skipped).saturating_add(i);
            segment(msn, flags.rotate_left((i % 8) as u32), if i + 2 >= *count { listed_parts } else { 0 })
        })
        .collect::<Vec<_>>();
    let end = first.saturating_add(skipped).saturating_add(segments.len() as u64);
    Some(Media {
        target_duration: (flags & 0x40 == 0).then_some(2),
        media_sequence: *first,
        discontinuity_sequence: u64::from(flags >> 6),
        endlist: flags & 0x20 != 0 && op % 3 == 0,
        segments,
        open: (open_parts > 0).then(|| OpenSegment {
            parts: (0..open_parts).map(|i| part(end, i, flags)).collect(),
            map: None,
            keys: Arc::from(Vec::new()),
            discontinuity: flags & 2 != 0,
            program_date_time_us: None,
            bitrate_kbps: None,
            gap: false,
        }),
        part_target_us: (shape != 0).then_some(500_000),
        server_control: Some(ServerControl {
            can_block_reload: flags & 1 != 0,
            can_skip_until_us: (flags & 2 != 0).then_some(u64::from(amount as u8) * 1_000_000),
            can_skip_dateranges: flags & 4 != 0,
            hold_back_us: (flags & 8 != 0).then_some(u64::MAX),
            part_hold_back_us: (flags & 16 != 0).then_some(amount * 100_000),
        }),
        skip: (skipped > 0).then(|| Skip { segments: skipped, recently_removed: Vec::new() }),
        ..Media::default()
    })
}

/// What has been given since the last restart.
#[derive(Default)]
struct Given {
    segment: Option<u64>,
    part: Option<(u64, u32)>,
}

impl Given {
    fn take(&mut self, events: &[Event]) -> Result<(), String> {
        for event in events {
            match event {
                Event::Reset => *self = Self::default(),
                Event::Segment(s) => {
                    if self.segment.is_some_and(|last| s.msn <= last) {
                        return Err(format!("segment {} given twice or out of order", s.msn));
                    }
                    self.segment = Some(s.msn);
                }
                Event::Part(p) => {
                    let key = (p.msn, p.index);
                    if self.part.is_some_and(|last| key <= last) || self.segment.is_some_and(|s| p.msn <= s) {
                        return Err(format!("part {key:?} given twice or after its segment"));
                    }
                    self.part = Some(key);
                }
                Event::Missed(0) => return Err("zero segments missed".into()),
                Event::Missed(_) | Event::Discontinuity { .. } | Event::Ended => {}
            }
        }
        Ok(())
    }
}

fn merge(window: &mut Window, given: &mut Given, media: &Media) -> Result<(), String> {
    let before = (window.len(), window.end_msn());
    match window.update(media) {
        Ok(delta) => {
            given.take(&delta.events)?;
            let total = media.skipped() + media.segments.len() as u64;
            if !delta.stale && (window.len() as u64 != total || window.end_msn() != Some(media.media_sequence + total))
            {
                return Err("the window is not the playlist it merged".into());
            }
        }
        Err(e) => {
            if (window.len(), window.end_msn()) != before {
                return Err(format!("a refused reload ({e}) changed the window"));
            }
        }
    }
    if window.len() > MAX_WINDOW_SEGMENTS {
        return Err("more segments held than the limit".into());
    }
    let skip = window.skip_request(1);
    if window.reload_query(skip).contains(char::is_whitespace) {
        return Err("a reload query with a space".into());
    }
    if let (Some(join), Some(first), Some(end)) = (window.join_point(), window.first_msn(), window.end_msn())
        && (join.msn < first || join.msn > end)
    {
        return Err("a join point outside the window".into());
    }
    Ok(())
}

/// Any bytes as a run of reloads.
pub fn window_bytes(data: &[u8]) -> Result<(), String> {
    let limits = Limits { max_bytes: 16 * 1024, max_segments: 300, max_parts: 300, ..Limits::default() };
    // The pieces of the input read as playlists, one window.
    let (mut window, mut given) = (Window::new(), Given::default());
    for piece in data.split(|&b| b == 0).take(MAX_RELOADS) {
        if let Ok(Playlist::Media(media)) = parse(piece, &limits) {
            merge(&mut window, &mut given, &media)?;
        }
    }
    // The input as the moves of an origin, the same window.
    let mut bytes = Bytes(data.iter());
    let (mut first, mut count) = (0, 3);
    for _ in 0..MAX_RELOADS {
        let Some(media) = reload(&mut bytes, &mut first, &mut count) else { break };
        merge(&mut window, &mut given, &media)?;
    }
    Ok(())
}
