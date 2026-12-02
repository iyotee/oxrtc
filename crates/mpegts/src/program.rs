//! What a program is: the PAT's list and each PMT's streams with their
//! descriptors (ISO/IEC 13818-1, 2.4.4 and 2.6), and what a stream carries.

/// What an elementary stream carries, from its `stream_type`, its
/// registration descriptor and its descriptor tags. Reading a kind is
/// recognising it, not decoding it: a decoder is another crate's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamKind {
    /// MPEG-1 video (`0x01`).
    Mpeg1Video,
    /// MPEG-2 video (`0x02`).
    Mpeg2Video,
    /// MPEG-4 part 2 video (`0x10`).
    Mpeg4Video,
    /// H.264 (`0x1B`).
    H264,
    /// H.265 (`0x24`, or private data registered `HEVC`).
    H265,
    /// AV1 (registration `AV01`).
    Av1,
    /// MPEG-1 or MPEG-2 audio, layers I to III (`0x03`, `0x04`).
    MpegAudio,
    /// AAC in ADTS (`0x0F`).
    AacAdts,
    /// AAC in LATM (`0x11`).
    AacLatm,
    /// AC-3 (`0x81`, the DVB descriptor `0x6A`, registration `AC-3`).
    Ac3,
    /// Enhanced AC-3 (`0x87`, the DVB descriptor `0x7A`, registration `EAC3`).
    Eac3,
    /// DTS (`0x82`, `0x85`, `0x86`, the descriptor `0x7B`, registration `DTS1` to `DTS3`).
    Dts,
    /// Opus (private data registered `Opus`, or go2rtc's `0xEB`).
    Opus,
    /// G.711 A-law as some cameras write it (`0x90`).
    Pcma,
    /// G.711 mu-law as some cameras write it (`0x91`).
    Pcmu,
    /// KLV metadata (registration `KLVA`).
    Klv,
    /// Another metadata stream (`0x15`).
    Metadata,
    /// Subtitles or teletext (the DVB descriptors `0x56`, `0x59`).
    Subtitle,
    /// Anything else.
    Other,
}

impl StreamKind {
    /// The kind of a stream.
    pub fn of(stream_type: u8, registration: Option<[u8; 4]>, tags: &[u8]) -> Self {
        let named = |name: &[u8; 4]| registration.as_ref() == Some(name);
        match stream_type {
            0x01 => Self::Mpeg1Video,
            0x02 => Self::Mpeg2Video,
            0x03 | 0x04 => Self::MpegAudio,
            0x0F => Self::AacAdts,
            0x10 => Self::Mpeg4Video,
            0x11 => Self::AacLatm,
            0x15 => Self::Metadata,
            0x1B => Self::H264,
            0x24 => Self::H265,
            0x81 => Self::Ac3,
            0x82 | 0x85 | 0x86 => Self::Dts,
            0x87 => Self::Eac3,
            0x90 => Self::Pcma,
            0x91 => Self::Pcmu,
            0xEB => Self::Opus,
            _ if named(b"Opus") => Self::Opus,
            _ if named(b"HEVC") => Self::H265,
            _ if named(b"AV01") => Self::Av1,
            _ if named(b"KLVA") => Self::Klv,
            _ if named(b"AC-3") || tags.contains(&0x6A) => Self::Ac3,
            _ if named(b"EAC3") || tags.contains(&0x7A) => Self::Eac3,
            _ if named(b"DTS1") || named(b"DTS2") || named(b"DTS3") || tags.contains(&0x7B) => Self::Dts,
            _ if tags.contains(&0x56) || tags.contains(&0x59) => Self::Subtitle,
            _ => Self::Other,
        }
    }

    /// Whether the kind is a picture.
    pub fn is_video(self) -> bool {
        matches!(
            self,
            Self::Mpeg1Video | Self::Mpeg2Video | Self::Mpeg4Video | Self::H264 | Self::H265 | Self::Av1
        )
    }

    /// Whether the kind is sound.
    pub fn is_audio(self) -> bool {
        matches!(
            self,
            Self::MpegAudio
                | Self::AacAdts
                | Self::AacLatm
                | Self::Ac3
                | Self::Eac3
                | Self::Dts
                | Self::Opus
                | Self::Pcma
                | Self::Pcmu
        )
    }
}

/// A stream the PMT lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Its PID.
    pub pid: u16,
    /// Its `stream_type`.
    pub stream_type: u8,
    /// What it carries.
    pub kind: StreamKind,
    /// The four bytes of its registration descriptor (`Opus`, `HEVC`, `AC-3`), when it has one.
    pub registration: Option<[u8; 4]>,
    /// The language of its first ISO 639 descriptor (three letters).
    pub language: Option<[u8; 3]>,
    /// That descriptor's `audio_type`.
    pub audio_type: Option<u8>,
    /// The `component_tag` of its stream identifier descriptor.
    pub component_tag: Option<u8>,
    /// Every descriptor, tag and length first, as the PMT carries them (at most 1023 bytes).
    pub descriptors: Vec<u8>,
}

impl StreamInfo {
    /// The body of this stream's first descriptor with `tag`.
    pub fn descriptor(&self, tag: u8) -> Option<&[u8]> {
        descriptors(&self.descriptors).find(|(t, _)| *t == tag).map(|(_, body)| body)
    }
}

/// A program: its PAT entry and, once its PMT has been read, its streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramInfo {
    /// `program_number`.
    pub number: u16,
    /// The PID of its PMT.
    pub pmt_pid: u16,
    /// The PMT's `version_number`; `None` until the PMT is read.
    pub version: Option<u8>,
    /// The PID that carries its clock (`None` when the PMT says 0x1FFF).
    pub pcr_pid: Option<u16>,
    /// Its streams, in the PMT's order; empty until the PMT is read.
    pub streams: Vec<StreamInfo>,
}

impl ProgramInfo {
    pub(crate) fn listed(number: u16, pmt_pid: u16) -> Self {
        Self { number, pmt_pid, version: None, pcr_pid: None, streams: Vec::new() }
    }
}

/// The descriptors of a loop: (tag, body), up to the first one cut short.
pub(crate) fn descriptors(raw: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut rest = raw;
    std::iter::from_fn(move || {
        let (&tag, after) = rest.split_first()?;
        let (&length, after) = after.split_first()?;
        let body = after.get(..usize::from(length))?;
        rest = after.get(usize::from(length)..)?;
        Some((tag, body))
    })
}

fn pid_of(b: &[u8]) -> Option<u16> {
    let [hi, lo, ..] = b else { return None };
    Some((u16::from(hi & 0x1F) << 8) | u16::from(*lo))
}

fn length_of(b: &[u8]) -> Option<usize> {
    let [hi, lo, ..] = b else { return None };
    Some((usize::from(hi & 0x0F) << 8) | usize::from(*lo))
}

/// The (program number, PID) pairs of a PAT section's body.
pub(crate) fn parse_pat(body: &[u8]) -> Vec<(u16, u16)> {
    body.chunks_exact(4)
        .filter_map(|entry| {
            let [a, b, rest @ ..] = entry else { return None };
            Some((u16::from_be_bytes([*a, *b]), pid_of(rest)?))
        })
        .collect()
}

fn stream(stream_type: u8, pid: u16, raw: &[u8]) -> StreamInfo {
    let mut registration = None;
    let mut language = None;
    let mut audio_type = None;
    let mut component_tag = None;
    let mut tags = Vec::new();
    for (tag, body) in descriptors(raw) {
        tags.push(tag);
        match tag {
            0x05 if registration.is_none() => registration = body.first_chunk::<4>().copied(),
            0x0A if language.is_none() => {
                if let Some(&[a, b, c, kind]) = body.first_chunk::<4>() {
                    language = Some([a, b, c]);
                    audio_type = Some(kind);
                }
            }
            0x52 if component_tag.is_none() => component_tag = body.first().copied(),
            _ => {}
        }
    }
    StreamInfo {
        pid,
        stream_type,
        kind: StreamKind::of(stream_type, registration, &tags),
        registration,
        language,
        audio_type,
        component_tag,
        descriptors: raw.to_vec(),
    }
}

/// A PMT section's body: the clock's PID, the streams (a PID listed twice
/// once, at most `max` of them) and how many were left out.
pub(crate) fn parse_pmt(body: &[u8], max: usize) -> Option<(Option<u16>, Vec<StreamInfo>, usize)> {
    let pcr = pid_of(body)?;
    let info = length_of(body.get(2..)?)?;
    let mut rest = body.get(4 + info..)?;
    let mut streams: Vec<StreamInfo> = Vec::new();
    let mut left_out = 0;
    while !rest.is_empty() {
        let head = rest.get(..5)?;
        let stream_type = *head.first()?;
        let pid = pid_of(head.get(1..)?)?;
        let length = length_of(head.get(3..)?)?;
        let raw = rest.get(5..5 + length)?;
        rest = rest.get(5 + length..)?;
        if streams.iter().any(|s| s.pid == pid) {
            continue;
        }
        if streams.len() >= max {
            left_out += 1;
            continue;
        }
        streams.push(stream(stream_type, pid, raw));
    }
    Some(((pcr != 0x1FFF).then_some(pcr), streams, left_out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pat_lists_programs_and_the_network() {
        let body = [0, 0, 0xE0, 0x10, 0, 1, 0xF0, 0x00, 0, 2, 0xE1, 0x00];
        assert_eq!(parse_pat(&body), vec![(0, 0x10), (1, 0x1000), (2, 0x100)]);
        assert!(parse_pat(&body[..6]).len() == 1, "a cut entry is left out");
    }

    #[test]
    fn a_pmt_gives_streams_with_their_descriptors() {
        let mut body = vec![0xE1, 0x00, 0xF0, 0x00];
        body.extend_from_slice(&[0x1B, 0xE1, 0x00, 0xF0, 0x00]);
        let opus = [0x05, 4, b'O', b'p', b'u', b's', 0x7F, 2, 0x80, 2];
        body.extend_from_slice(&[0x06, 0xE1, 0x01, 0xF0, opus.len() as u8]);
        body.extend_from_slice(&opus);
        let lang = [0x0A, 4, b'f', b'r', b'a', 1, 0x52, 1, 7];
        body.extend_from_slice(&[0x0F, 0xE1, 0x02, 0xF0, lang.len() as u8]);
        body.extend_from_slice(&lang);
        let (pcr, streams, left_out) = parse_pmt(&body, 32).unwrap();
        assert_eq!((pcr, left_out), (Some(0x100), 0));
        let kinds: Vec<_> = streams.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [StreamKind::H264, StreamKind::Opus, StreamKind::AacAdts]);
        assert_eq!(streams[1].registration, Some(*b"Opus"));
        assert_eq!(streams[1].descriptor(0x7F), Some(&[0x80, 2][..]));
        assert_eq!(streams[2].language, Some(*b"fra"));
        assert_eq!((streams[2].audio_type, streams[2].component_tag), (Some(1), Some(7)));
        assert!(streams[0].kind.is_video() && streams[2].kind.is_audio());
    }

    #[test]
    fn a_pmt_is_bounded_and_refuses_what_is_cut() {
        let mut body = vec![0xFF, 0xFF, 0xF0, 0x00];
        for pid in 0x100u16..0x108 {
            body.extend_from_slice(&[0x1B, 0xE0 | (pid >> 8) as u8, pid as u8, 0xF0, 0x00]);
        }
        body.extend_from_slice(&[0x1B, 0xE1, 0x00, 0xF0, 0x00]); // a PID listed twice
        let (pcr, streams, left_out) = parse_pmt(&body, 5).unwrap();
        assert_eq!((pcr, streams.len(), left_out), (None, 5, 3));
        assert!(parse_pmt(&body[..body.len() - 2], 32).is_none());
        assert!(parse_pmt(&[0xE1], 32).is_none());
    }

    #[test]
    fn kinds_follow_the_registration_and_the_tags() {
        assert_eq!(StreamKind::of(0x06, Some(*b"HEVC"), &[]), StreamKind::H265);
        assert_eq!(StreamKind::of(0x06, None, &[0x6A]), StreamKind::Ac3);
        assert_eq!(StreamKind::of(0x06, None, &[0x7A]), StreamKind::Eac3);
        assert_eq!(StreamKind::of(0x06, Some(*b"KLVA"), &[]), StreamKind::Klv);
        assert_eq!(StreamKind::of(0x06, None, &[0x59]), StreamKind::Subtitle);
        assert_eq!(StreamKind::of(0x06, None, &[]), StreamKind::Other);
        assert_eq!(StreamKind::of(0x90, None, &[]), StreamKind::Pcma);
        assert_eq!(StreamKind::of(0xEB, None, &[]), StreamKind::Opus);
    }
}
