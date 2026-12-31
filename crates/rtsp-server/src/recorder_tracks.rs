//! The medias of a publication: built from the announced SDP, named by their
//! `SETUP`.

use oxrtc_depacketize::TrackDepacketizer;

use crate::sdp::{Announced, Announcement, Medium};

/// A media of the announcement.
pub(crate) struct Track {
    /// Its `a=control`, which names it in a `SETUP`.
    pub(crate) control: Option<String>,
    /// How it is carried; `None` for a media this server does not carry,
    /// whose `SETUP` is answered and whose data is dropped.
    pub(crate) carried: Option<Carried>,
    /// Interleaved RTP and RTCP channels, once set up.
    pub(crate) channels: Option<(u8, u8)>,
}

/// What a carried media needs to become frames.
pub(crate) struct Carried {
    pub(crate) announced: Announced,
    pub(crate) depacketizer: TrackDepacketizer,
}

/// The medias of an announced SDP as tracks to set up, in the order the SDP
/// listed them, and the names (`audio aac`) of those whose codec is carried
/// but whose description no depacketizer can use (AAC without its `config=`,
/// H.264 on another clock than 90000): each is one that is not carried, and
/// the publisher is told which.
pub(crate) fn tracks_of(announcement: Announcement, max_frame_bytes: usize) -> (Vec<Track>, Vec<String>) {
    let mut unusable = Vec::new();
    let tracks = announcement
        .media
        .into_iter()
        .map(|medium| match medium {
            Medium::Carried(announced) => {
                let control = announced.control.clone();
                let built = TrackDepacketizer::new(announced.spec.clone(), announced.info.codec, max_frame_bytes);
                let carried = match built {
                    Ok(depacketizer) => Some(Carried { announced, depacketizer }),
                    Err(why) => {
                        // The name is the codec's own; the reason quotes the SDP, escaped.
                        let name = format!("{} {}", announced.info.kind.as_str(), announced.info.codec.as_str());
                        tracing::debug!(media = %name, ?why, "rtsp: an announced media cannot be read");
                        unusable.push(name);
                        None
                    }
                };
                Track { control, carried, channels: None }
            }
            Medium::Skipped(skipped) => Track { control: skipped.control, carried: None, channels: None },
        })
        .collect();
    (tracks, unusable)
}

/// The path of a URL, without its scheme, authority, query and outer slashes
/// (`rtsp://h:554/live/trackID=1?x=1` is `live/trackID=1`); a bare path is
/// itself.
fn url_path(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest.split_once('/').map_or("", |(_, path)| path));
    rest.trim_matches('/')
}

/// The track a `SETUP` of `uri` means: the whole control, absolute or
/// relative, then its last segment (an encoder that wrote its own address in
/// an absolute control is behind another one by the time it reaches us), then
/// the first media not yet set up (no control at all: the URL itself, in
/// order).
pub(crate) fn find(tracks: &[Track], uri: &str) -> Option<usize> {
    let wanted = url_path(uri);
    let controls = || tracks.iter().enumerate().filter_map(|(i, t)| Some((i, t.control.as_deref()?)));
    let whole = controls().find(|(_, c)| {
        let c = if c.contains("://") || c.starts_with('/') { url_path(c) } else { c.trim_matches('/') };
        !c.is_empty() && (wanted == c || wanted.ends_with(&format!("/{c}")))
    });
    let last = || {
        let tail = wanted.rsplit('/').next().filter(|t| !t.is_empty())?;
        controls().find(|(_, c)| url_path(c).rsplit('/').next() == Some(tail))
    };
    whole.or_else(last).map(|(i, _)| i).or_else(|| tracks.iter().position(|t| t.channels.is_none()))
}
