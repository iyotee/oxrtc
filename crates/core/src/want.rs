//! What a consumer wants from a stream: which media, which codecs.

use crate::error::WantError;
use crate::media::{Codec, MediaKind};

/// The wish for one kind of media.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum MediaWant {
    /// Not wanted.
    #[default]
    Skip,
    /// Any codec.
    Any,
    /// One of these codecs, in order of preference.
    OneOf(Vec<Codec>),
}

impl MediaWant {
    /// Whether this media is wanted at all.
    pub fn is_wanted(&self) -> bool {
        !matches!(self, Self::Skip)
    }

    /// Whether `codec` satisfies the wish.
    pub fn accepts(&self, codec: Codec) -> bool {
        match self {
            Self::Skip => false,
            Self::Any => true,
            Self::OneOf(codecs) => codecs.contains(&codec),
        }
    }

    /// What satisfies both this wish and `filter`, in this wish's order of
    /// preference (a consumer's wish read through a relay's query).
    pub fn narrow(&self, filter: &MediaWant) -> MediaWant {
        match (self, filter) {
            (Self::Skip, _) | (_, Self::Skip) => Self::Skip,
            (Self::Any, other) | (other, Self::Any) => other.clone(),
            (Self::OneOf(mine), Self::OneOf(theirs)) => {
                let both: Vec<Codec> = mine.iter().copied().filter(|c| theirs.contains(c)).collect();
                if both.is_empty() { Self::Skip } else { Self::OneOf(both) }
            }
        }
    }

    fn widen(&mut self, other: MediaWant) {
        *self = match (std::mem::take(self), other) {
            (Self::Any, _) | (_, Self::Any) => Self::Any,
            (Self::Skip, w) | (w, Self::Skip) => w,
            (Self::OneOf(mut a), Self::OneOf(b)) => {
                for c in b {
                    if !a.contains(&c) {
                        a.push(c);
                    }
                }
                Self::OneOf(a)
            }
        };
    }
}

/// The order in which a consumer that can take several codecs of a media is
/// given them, whatever egress it reads (a WebRTC offer, an MSE codec list):
/// the camera's own H.265 before an H.264 transcode; Opus, then AAC, then the
/// PCM family. Each egress keeps the codecs it carries ([`Want::preferred`]).
///
/// It ranks every codec a source can offer (F30 CDC1), the ones no egress
/// carries yet included, and a reader still gets only what its [`Want`] lists:
/// listing a codec here changes nothing for a reader that does not ask for it.
/// Video: H.265, H.264, VP9, AV1, VP8, MPEG-4, MPEG-1/2. Audio: Opus, AAC,
/// G.722, MPEG audio, AC-3, E-AC-3, FLAC, G.711, L24, L16, L8, G.726. Motion
/// JPEG and the data and pass-through codecs are not ranked.
pub const PREFERENCE: [Codec; 20] = [
    Codec::H265,
    Codec::H264,
    Codec::Vp9,
    Codec::Av1,
    Codec::Vp8,
    Codec::Mpeg4Video,
    Codec::Mpeg12Video,
    Codec::Opus,
    Codec::Aac,
    Codec::G722,
    Codec::MpegAudio,
    Codec::Ac3,
    Codec::Eac3,
    Codec::Flac,
    Codec::Pcma,
    Codec::Pcmu,
    Codec::L24,
    Codec::L16,
    Codec::L8,
    Codec::G726,
];

/// The codecs of `kind` among `accepted`, in the order of [`PREFERENCE`].
pub fn preferred(kind: MediaKind, accepted: &[Codec]) -> Vec<Codec> {
    PREFERENCE.iter().copied().filter(|c| c.kind() == kind && accepted.contains(c)).collect()
}

/// A consumer's wish for video, audio and data.
///
/// Data (KLV, other metadata) is never taken by default: [`Want::all`] and a
/// query that does not name `data` leave it [`MediaWant::Skip`], so an egress
/// that does not ask for it never sees a data track (F30 CDC4, D234).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Want {
    /// Video.
    pub video: MediaWant,
    /// Audio.
    pub audio: MediaWant,
    /// Data tracks.
    pub data: MediaWant,
}

impl Want {
    /// Every picture and sound, any codec; no data track.
    pub fn all() -> Self {
        Self { video: MediaWant::Any, audio: MediaWant::Any, data: MediaWant::Skip }
    }

    /// The wish for `kind`.
    pub fn get(&self, kind: MediaKind) -> &MediaWant {
        match kind {
            MediaKind::Video => &self.video,
            MediaKind::Audio => &self.audio,
            MediaKind::Data => &self.data,
        }
    }

    /// What a consumer able to take each of `accepted` asks for: each media
    /// in the order of [`PREFERENCE`], skipped when it takes none of it.
    pub fn preferred(accepted: &[Codec]) -> Self {
        let wish = |kind| {
            let codecs = preferred(kind, accepted);
            if codecs.is_empty() { MediaWant::Skip } else { MediaWant::OneOf(codecs) }
        };
        // The data codecs are not ranked ([`PREFERENCE`]): an egress that
        // takes some takes them in the order it lists them.
        let data: Vec<Codec> =
            accepted.iter().copied().filter(|c| c.kind() == MediaKind::Data && !c.is_pass_through()).collect();
        let data = if data.is_empty() { MediaWant::Skip } else { MediaWant::OneOf(data) };
        Self { video: wish(MediaKind::Video), audio: wish(MediaKind::Audio), data }
    }

    /// Whether nothing at all is wanted.
    pub fn is_empty(&self) -> bool {
        !self.video.is_wanted() && !self.audio.is_wanted() && !self.data.is_wanted()
    }

    /// Reads go2rtc's query notation: `video`, `video=h264`, `video=h264,h265`
    /// (or the key repeated), `audio=opus`; `copy`, `all` and `any` mean any
    /// codec. A query naming no media wants everything; one that names a media
    /// excludes the other. Other keys belong to the protocol and are ignored.
    ///
    /// `data` and `data=klv` are oxrtc's own (go2rtc has no data tracks): they
    /// add the data tracks (of those codecs) to what the rest of the query
    /// wants and never exclude a picture or a sound, so `?data` is everything
    /// and the data, `?video&data` the picture and the data. A query that does
    /// not name `data` wants none.
    pub fn from_query(query: &str) -> Result<Self, WantError> {
        let mut want = Self::default();
        let mut named = false;
        for pair in query.trim_start_matches('?').split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let (kind, slot) = match key {
                "video" => (MediaKind::Video, &mut want.video),
                "audio" => (MediaKind::Audio, &mut want.audio),
                "data" => (MediaKind::Data, &mut want.data),
                _ => continue,
            };
            named |= kind != MediaKind::Data;
            slot.widen(parse_codecs(kind, value)?);
        }
        if !named {
            want.video = MediaWant::Any;
            want.audio = MediaWant::Any;
        }
        Ok(want)
    }
}

fn parse_codecs(kind: MediaKind, value: &str) -> Result<MediaWant, WantError> {
    let mut codecs = Vec::new();
    for name in value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if matches!(name, "copy" | "all" | "any") {
            return Ok(MediaWant::Any);
        }
        let codec = Codec::parse(name).ok_or_else(|| WantError::UnknownCodec(name.chars().take(32).collect()))?;
        if codec.kind() != kind {
            return Err(WantError::WrongKind { codec: codec.as_str(), kind: kind.as_str() });
        }
        if !codecs.contains(&codec) {
            codecs.push(codec);
        }
    }
    Ok(if codecs.is_empty() { MediaWant::Any } else { MediaWant::OneOf(codecs) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go2rtc_queries() {
        assert_eq!(Want::from_query("").unwrap(), Want::all());
        assert_eq!(Want::from_query("timeout=5").unwrap(), Want::all());
        let w = Want::from_query("?video").unwrap();
        assert_eq!((w.video, w.audio), (MediaWant::Any, MediaWant::Skip));
        let w = Want::from_query("video=copy&audio=opus").unwrap();
        assert_eq!((w.video, w.audio), (MediaWant::Any, MediaWant::OneOf(vec![Codec::Opus])));
        let w = Want::from_query("video=h264&video=hevc").unwrap();
        assert_eq!(w.video, MediaWant::OneOf(vec![Codec::H264, Codec::H265]));
        let w = Want::from_query("video=h264,h265&audio").unwrap();
        assert_eq!((w.video, w.audio), (MediaWant::OneOf(vec![Codec::H264, Codec::H265]), MediaWant::Any));
    }

    #[test]
    fn narrowing_keeps_what_both_accept_in_the_consumers_order() {
        let one_of = |c: &[Codec]| MediaWant::OneOf(c.to_vec());
        assert_eq!(MediaWant::Any.narrow(&MediaWant::Skip), MediaWant::Skip);
        assert_eq!(MediaWant::Skip.narrow(&MediaWant::Any), MediaWant::Skip);
        assert_eq!(MediaWant::Any.narrow(&MediaWant::Any), MediaWant::Any);
        assert_eq!(MediaWant::Any.narrow(&one_of(&[Codec::Opus])), one_of(&[Codec::Opus]));
        assert_eq!(one_of(&[Codec::Pcma]).narrow(&MediaWant::Any), one_of(&[Codec::Pcma]));
        let mine = one_of(&[Codec::H265, Codec::H264]);
        assert_eq!(mine.narrow(&one_of(&[Codec::H264, Codec::H265])), mine, "the consumer's preference");
        assert_eq!(mine.narrow(&one_of(&[Codec::H264])), one_of(&[Codec::H264]));
        assert_eq!(one_of(&[Codec::Opus]).narrow(&one_of(&[Codec::Pcma])), MediaWant::Skip, "nothing in common");
    }

    #[test]
    fn one_order_of_preference_for_every_egress() {
        // Every codec an egress chooses among, once each: not JPEG (sent as it
        // is), nor the data and pass-through codecs (nothing to choose between).
        let chosen: Vec<Codec> = Codec::ALL
            .into_iter()
            .filter(|c| *c != Codec::Jpeg && c.kind() != MediaKind::Data && !c.is_pass_through())
            .collect();
        assert_eq!(PREFERENCE.len(), chosen.len());
        assert!(chosen.iter().all(|c| PREFERENCE.contains(c)));
        for kind in [MediaKind::Video, MediaKind::Audio] {
            let ranked: Vec<Codec> = PREFERENCE.into_iter().filter(|c| c.kind() == kind).collect();
            assert_eq!(preferred(kind, &Codec::ALL), ranked, "the ranking of {kind:?}, once each");
        }
        // The order does not depend on the consumer's.
        let listed = [Codec::L16, Codec::Pcmu, Codec::Pcma, Codec::Aac, Codec::Opus, Codec::H264, Codec::H265];
        let want = Want::preferred(&listed);
        assert_eq!(want.video, MediaWant::OneOf(vec![Codec::H265, Codec::H264]), "the camera's H.265 first");
        assert_eq!(want.audio, MediaWant::OneOf(vec![Codec::Opus, Codec::Aac, Codec::Pcma, Codec::Pcmu, Codec::L16]));
        assert_eq!(Want::preferred(&[Codec::Opus]).video, MediaWant::Skip, "no video taken");
        assert!(Want::preferred(&[Codec::Jpeg]).is_empty());
    }

    #[test]
    fn the_new_names_are_read_from_a_query() {
        let w = Want::from_query("video=vp9,av1,vp8&audio=mp3,ac-3,g722").unwrap();
        assert_eq!(w.video, MediaWant::OneOf(vec![Codec::Vp9, Codec::Av1, Codec::Vp8]));
        assert_eq!(w.audio, MediaWant::OneOf(vec![Codec::MpegAudio, Codec::Ac3, Codec::G722]));
        assert_eq!(Want::default().get(MediaKind::Data), &MediaWant::Skip, "no consumer asks for data by default");
    }

    #[test]
    fn refuses_unknown_and_misplaced_codecs() {
        assert!(matches!(Want::from_query("video=vp7"), Err(WantError::UnknownCodec(_))));
        assert!(matches!(Want::from_query("video=klv"), Err(WantError::WrongKind { .. })), "data is not a video");
        assert!(matches!(Want::from_query("audio=vp9"), Err(WantError::WrongKind { .. })));
        assert!(matches!(Want::from_query("audio=h264"), Err(WantError::WrongKind { .. })));
    }

    #[test]
    fn data_is_asked_for_by_name_and_never_taken_by_default() {
        assert_eq!(Want::all().data, MediaWant::Skip);
        assert_eq!(Want::from_query("video&audio").unwrap().data, MediaWant::Skip);
        assert!(!Want { data: MediaWant::Any, ..Want::default() }.is_empty());
        assert!(Want::default().is_empty());
        // `data` adds to the rest of the query and never excludes a picture or a sound.
        let w = Want::from_query("data").unwrap();
        assert_eq!((w.video, w.audio, w.data), (MediaWant::Any, MediaWant::Any, MediaWant::Any));
        let w = Want::from_query("?data=klv").unwrap();
        assert_eq!((w.video, w.audio, w.data), (MediaWant::Any, MediaWant::Any, MediaWant::OneOf(vec![Codec::Klv])));
        let w = Want::from_query("video=h264&data=klv,smpte336m").unwrap();
        assert_eq!((&w.video, &w.audio), (&MediaWant::OneOf(vec![Codec::H264]), &MediaWant::Skip));
        assert_eq!(w.data, MediaWant::OneOf(vec![Codec::Klv]), "the alias names the same codec once");
        assert_eq!(w.get(MediaKind::Data), &w.data);
        let w = Want::from_query("data=copy&audio=opus").unwrap();
        assert_eq!((w.video, w.audio, w.data), (MediaWant::Skip, MediaWant::OneOf(vec![Codec::Opus]), MediaWant::Any));
        assert!(matches!(Want::from_query("data=h264"), Err(WantError::WrongKind { .. })), "a video is no data");
        assert!(matches!(Want::from_query("data=opus"), Err(WantError::WrongKind { .. })));
        assert!(matches!(Want::from_query("data=nope"), Err(WantError::UnknownCodec(_))));
    }

    #[test]
    fn an_egress_that_lists_a_data_codec_takes_it_and_one_that_does_not_takes_none() {
        assert_eq!(Want::preferred(&[Codec::H264, Codec::Opus]).data, MediaWant::Skip);
        let w = Want::preferred(&[Codec::H264, Codec::Klv]);
        assert_eq!(w.data, MediaWant::OneOf(vec![Codec::Klv]));
        assert!(!Want::preferred(&[Codec::Klv]).is_empty());
        assert_eq!(Want::preferred(&[Codec::PassData]).data, MediaWant::Skip, "pass-through is chosen apart");
    }
}
