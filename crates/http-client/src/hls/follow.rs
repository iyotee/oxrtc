//! The reloads of the media playlist: when to ask again, and which segments
//! are new.

use std::time::Duration;

use oxrtc_core::SourceError;
use oxrtc_hls_playlist::{Event, Key, KeyMethod, Media, NewSegment, Playlist, Window};
use oxrtc_net::Class;
use tokio::sync::mpsc::Sender;
use tracing::{debug, warn};
use url::Url;

use super::feed::{Job, KeyRef, Resource};
use super::load::{Answer, Loaded, load, resolve};
use super::{Settings, Shared, StartAt};
use crate::client::{Client, Request};
use crate::ranges::ByteRange;
use crate::reply::Kind;

/// The media playlist the reloads ask for.
pub(super) struct Source {
    pub(super) url: Url,
    /// The class of the master that named it, `None` for the source's own URL.
    pub(super) reference: Option<Class>,
}

/// What is kept from one reload to the next.
struct State {
    window: Window,
    /// Nothing before this media sequence number is read.
    from: Option<u64>,
    /// The next segment does not continue the last one.
    broken: bool,
    etag: Option<String>,
    last_modified: Option<String>,
}

/// Follows the playlist until it ends, naming each segment to `jobs` once.
pub(super) async fn follow(
    client: &Client,
    settings: &Settings,
    shared: &Shared,
    source: Source,
    first: Answer,
    jobs: Sender<Job>,
) -> Result<(), SourceError> {
    let mut state = State { window: Window::new(), from: None, broken: false, etag: None, last_modified: None };
    let mut answer = Some(first);
    let mut unchanged: u32 = 0;
    let mut warned: Option<tokio::time::Instant> = None;
    loop {
        let mut changed = false;
        if let Some(Answer { body, url, class, etag, last_modified }) = answer.take() {
            match body {
                Loaded::NotModified => {}
                Loaded::Playlist(playlist) => {
                    let Playlist::Media(media) = *playlist else {
                        return Err(SourceError::Protocol("hls: a media playlist turned into a master".into()));
                    };
                    state.etag = etag;
                    state.last_modified = last_modified;
                    changed = state.take(&media, &url, class, settings, shared, &jobs).await?;
                }
            }
        }
        if state.window.ended() {
            return Ok(());
        }
        unchanged = if changed { 0 } else { unchanged.saturating_add(1) };
        tokio::time::sleep(pause(shared.target(), unchanged, settings.reload_min)).await;
        let request = Request {
            reference: source.reference,
            if_none_match: state.etag.clone(),
            if_modified_since: state.last_modified.clone(),
            ..Request::new(Kind::Playlist)
        };
        match load(client, &source.url, &request, None).await {
            Ok(loaded) => answer = Some(loaded),
            Err(SourceError::Auth) => return Err(SourceError::Auth),
            // An origin that restarts, rations or times out: asked again at the
            // next reload. The pacer's stall clock ends the run if it lasts.
            Err(error) => {
                if warned.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
                    warned = Some(tokio::time::Instant::now());
                    warn!(%error, "hls: the playlist could not be reloaded");
                }
                shared.failed(error);
            }
        }
    }
}

/// How long to wait before the next reload (RFC 8216 6.3.4): half the target
/// duration after a playlist that changed; after one that did not, half as long
/// again each time, up to the target duration.
fn pause(target: Duration, unchanged: u32, at_least: Duration) -> Duration {
    let target = if target.is_zero() { Duration::from_secs(2) } else { target };
    let mut pause = target / 2;
    for _ in 1..unchanged.min(8) {
        pause = (pause + pause / 2).min(target);
    }
    pause.max(at_least)
}

impl State {
    /// Merges one reload and names what is new. Whether the playlist changed.
    async fn take(
        &mut self,
        media: &Media,
        url: &Url,
        class: Option<Class>,
        settings: &Settings,
        shared: &Shared,
        jobs: &Sender<Job>,
    ) -> Result<bool, SourceError> {
        let first_load = self.window.end_msn().is_none();
        let delta = match self.window.update(media) {
            Ok(delta) => delta,
            Err(error) => {
                shared.failed(SourceError::Protocol(format!("hls: {error}")));
                return Ok(false);
            }
        };
        shared.set_target(self.window.target_duration_us());
        if first_load {
            self.from = Some(start_of(media, settings.start));
        }
        for event in delta.events {
            match event {
                Event::Reset => {
                    debug!("hls: the origin started over");
                    self.from = Some(start_of(media, settings.start));
                    self.broken = true;
                }
                Event::Missed(count) => {
                    debug!(count, "hls: segments left the playlist before they were read");
                    self.broken = true;
                }
                Event::Segment(new) => {
                    if self.from.is_some_and(|from| new.msn < from) {
                        continue;
                    }
                    if new.segment.gap {
                        self.broken = true;
                        continue;
                    }
                    if let Some(mut job) = job(&new, url, class)? {
                        job.discontinuity |= std::mem::take(&mut self.broken);
                        if jobs.send(job).await.is_err() {
                            return Ok(delta.changed);
                        }
                    }
                }
                Event::Discontinuity { .. } | Event::Part(_) | Event::Ended => {}
            }
        }
        Ok(delta.changed)
    }
}

/// The media sequence number a playlist is first read from.
fn start_of(media: &Media, start: StartAt) -> u64 {
    let count = media.segments.len();
    let skipped = match start {
        _ if media.endlist => 0,
        StartAt::Oldest => 0,
        StartAt::Back(back) => count.saturating_sub(usize::try_from(back).unwrap_or(count)),
        StartAt::Live => {
            let target_us = media.segments.iter().map(|s| s.duration_us).max().unwrap_or(0);
            let target_us = media.target_duration.map_or(target_us, |t| t.saturating_mul(1_000_000));
            let mut held = 0u64;
            let mut take = 0usize;
            for segment in media.segments.iter().rev() {
                held = held.saturating_add(segment.duration_us);
                if take > 0 && held > target_us.saturating_mul(2) {
                    break;
                }
                take += 1;
            }
            count - take
        }
    };
    media.media_sequence.saturating_add(media.skipped()).saturating_add(skipped as u64)
}

/// The requests a new segment stands for; `None` when its URIs name nothing
/// that can be asked for.
fn job(new: &NewSegment, url: &Url, class: Option<Class>) -> Result<Option<Job>, SourceError> {
    let segment = &new.segment;
    let range = |r: &oxrtc_hls_playlist::ByteRange| ByteRange { start: r.offset, len: Some(r.length) };
    let resource = |uri: &str, part: Option<&oxrtc_hls_playlist::ByteRange>| {
        resolve(url, uri).map(|url| Resource { url, range: part.map(range) })
    };
    let Some(media) = resource(&segment.uri, segment.byte_range.as_ref()) else {
        debug!(segment = new.msn, "hls: a segment URI that is not HTTP");
        return Ok(None);
    };
    let map = match &segment.map {
        None => None,
        Some(map) => match resource(&map.uri, map.byte_range.as_ref()) {
            Some(map) => Some(map),
            None => return Ok(None),
        },
    };
    let key = key_of(&segment.keys, new.msn, url)?;
    Ok(Some(Job {
        msn: new.msn,
        media,
        map,
        key,
        discontinuity: segment.discontinuity,
        date_us: segment.program_date_time_us,
        reference: class,
    }))
}

/// The key in force, if the segment is encrypted. A key of a DRM system is one
/// this server does not have.
fn key_of(keys: &[Key], msn: u64, url: &Url) -> Result<Option<KeyRef>, SourceError> {
    if keys.iter().all(|k| k.method == KeyMethod::None) {
        return Ok(None);
    }
    let ours =
        keys.iter().find(|k| matches!(k.method, KeyMethod::Aes128 | KeyMethod::SampleAes) && k.format() == "identity");
    let Some((key, uri)) = ours.and_then(|k| Some((k, k.uri.as_deref()?))) else {
        return Err(SourceError::Unsupported("hls: the segments are encrypted with a DRM system".into()));
    };
    let Some(url) = resolve(url, uri) else {
        return Err(SourceError::Unsupported("hls: a key URI that is not HTTP".into()));
    };
    // Without an IV attribute, the media sequence number is the vector.
    let iv = key.iv.unwrap_or_else(|| u128::from(msn).to_be_bytes());
    Ok(Some(KeyRef { method: key.method.clone(), url, iv }))
}

#[cfg(test)]
mod tests {
    use oxrtc_hls_playlist::{Limits, parse};

    use super::*;

    fn media(text: &str) -> Media {
        match parse(text.as_bytes(), &Limits::default()) {
            Ok(Playlist::Media(media)) => media,
            other => panic!("{other:?}"),
        }
    }

    fn live(durations: &[&str], tail: &str) -> Media {
        let mut text = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:10\n".to_owned();
        for (i, d) in durations.iter().enumerate() {
            text.push_str(&format!("#EXTINF:{d},\ns{i}.m4s\n"));
        }
        media(&(text + tail))
    }

    #[test]
    fn a_live_playlist_is_joined_two_target_durations_from_the_edge() {
        let six = live(&["2.0"; 6], "");
        assert_eq!(start_of(&six, StartAt::Live), 14, "the two newest");
        assert_eq!(start_of(&six, StartAt::Oldest), 10);
        assert_eq!(start_of(&six, StartAt::Back(1)), 15);
        assert_eq!(start_of(&six, StartAt::Back(100)), 10);
        assert_eq!(start_of(&live(&["5.0"; 3], ""), StartAt::Live), 12, "always one");
        assert_eq!(start_of(&live(&["1.0"; 6], ""), StartAt::Live), 12, "four of one second");
    }

    #[test]
    fn a_playlist_that_has_ended_is_read_from_the_start() {
        let ended = live(&["2.0"; 6], "#EXT-X-ENDLIST\n");
        assert_eq!(start_of(&ended, StartAt::Live), 10);
        assert_eq!(start_of(&ended, StartAt::Back(1)), 10);
    }

    #[test]
    fn a_reload_waits_half_a_target_and_backs_off_to_a_target() {
        let secs = Duration::from_secs_f64;
        let min = Duration::from_millis(500);
        assert_eq!(pause(secs(4.0), 0, min), secs(2.0));
        assert_eq!(pause(secs(4.0), 1, min), secs(2.0));
        assert_eq!(pause(secs(4.0), 2, min), secs(3.0));
        assert_eq!(pause(secs(4.0), 3, min), secs(4.0));
        assert_eq!(pause(secs(4.0), 30, min), secs(4.0));
        assert_eq!(pause(secs(0.2), 0, min), min);
    }

    #[test]
    fn the_key_of_a_segment_is_aes_of_identity_and_drm_is_refused() {
        let url = Url::parse("http://o/x/index.m3u8").unwrap();
        let key = |method: KeyMethod, format: Option<&str>| Key {
            method,
            uri: Some("k".into()),
            iv: None,
            key_format: format.map(str::to_owned),
            key_format_versions: None,
        };
        let found = key_of(&[key(KeyMethod::Aes128, None)], 7, &url).unwrap().unwrap();
        assert_eq!(found.url.as_str(), "http://o/x/k");
        assert_eq!(found.iv[15], 7);
        assert!(key_of(&[key(KeyMethod::None, None)], 7, &url).unwrap().is_none());
        assert!(key_of(&[], 7, &url).unwrap().is_none());
        let drm = key(KeyMethod::SampleAes, Some("com.apple.streamingkeydelivery"));
        assert!(matches!(key_of(&[drm], 7, &url), Err(SourceError::Unsupported(_))));
    }
}
