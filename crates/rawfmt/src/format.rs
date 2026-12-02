//! The formats a raw byte stream may be, and the hints that name one.

use std::fmt;

/// A G.711 or linear PCM stream with no header (a hint names it: nothing in
/// the bytes can).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PcmKind {
    /// G.711 A-law, one byte a sample.
    Alaw,
    /// G.711 mu-law, one byte a sample.
    Mulaw,
    /// Linear 16-bit PCM, big endian (the core's L16).
    L16,
}

/// What a byte stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// MPEG transport stream, `stride` bytes a packet: 188, 192 (M2TS, a
    /// 4-byte header before each) or 204 (Reed-Solomon bytes after each). A
    /// hint cannot tell them apart: it says 188 and the reader finds its own.
    MpegTs {
        /// Bytes from one sync byte to the next.
        stride: u16,
    },
    /// H.264 as Annex B.
    H264,
    /// H.265 as Annex B.
    H265,
    /// AAC in ADTS.
    Adts,
    /// RIFF/WAVE.
    Wav,
    /// YUV4MPEG2.
    Y4m,
    /// Flash Video.
    Flv,
    /// JPEG pictures one after the other (FFmpeg's `-f mjpeg`).
    Mjpeg,
    /// `multipart/x-mixed-replace` of JPEG pictures, with no HTTP head.
    MultipartJpeg,
    /// Sound with no header, by hint only.
    RawPcm {
        /// The coding.
        kind: PcmKind,
        /// Samples a second.
        rate: u32,
        /// Interleaved channels.
        channels: u8,
    },
}

/// The default rate of a raw PCM hint that names none.
pub const DEFAULT_PCM_RATE: u32 = 8000;
const MAX_HINT_BYTES: usize = 40;

/// Why a `#format=` hint was not taken. The hint is the operator's own text,
/// never the network's, so it is quoted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HintError {
    /// A name no format has.
    #[error("unknown format {0:?} (mpegts, h264, hevc, adts, wav, y4m, flv, mjpeg, mpjpeg, pcmu, pcma, l16)")]
    Unknown(String),
    /// A rate or a channel count outside what the PCM forms take.
    #[error("bad PCM parameters in {0:?}: /rate is 1000 to 192000, /channels 1 to 8")]
    Pcm(String),
}

impl Format {
    /// The name of the format, as the hint writes it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::MpegTs { .. } => "mpegts",
            Self::H264 => "h264",
            Self::H265 => "hevc",
            Self::Adts => "adts",
            Self::Wav => "wav",
            Self::Y4m => "y4m",
            Self::Flv => "flv",
            Self::Mjpeg => "mjpeg",
            Self::MultipartJpeg => "mpjpeg",
            Self::RawPcm { kind: PcmKind::Alaw, .. } => "pcma",
            Self::RawPcm { kind: PcmKind::Mulaw, .. } => "pcmu",
            Self::RawPcm { kind: PcmKind::L16, .. } => "l16",
        }
    }

    /// What a [`crate::Registry`] keys a reader by: the name, but one family
    /// for the three raw PCM forms (one reader takes the parameters).
    pub fn family(&self) -> &'static str {
        match self {
            Self::RawPcm { .. } => "pcm",
            other => other.name(),
        }
    }

    /// Whether only a hint can name this format: the bytes carry no mark of it.
    pub fn hint_only(&self) -> bool {
        matches!(self, Self::RawPcm { .. })
    }

    /// Reads a `#format=` hint: a name, and for the PCM forms `/rate` and
    /// `/rate/channels` (`l16/16000/2`; 8000 and mono by default).
    pub fn parse_hint(text: &str) -> Result<Self, HintError> {
        if text.len() > MAX_HINT_BYTES {
            return Err(HintError::Unknown(text.chars().take(16).collect()));
        }
        let lower = text.trim().to_ascii_lowercase();
        let mut parts = lower.split('/');
        let name = parts.next().unwrap_or_default();
        let kind = match name {
            "pcma" | "alaw" => Some(PcmKind::Alaw),
            "pcmu" | "mulaw" | "ulaw" => Some(PcmKind::Mulaw),
            "l16" | "pcm" => Some(PcmKind::L16),
            _ => None,
        };
        if let Some(kind) = kind {
            let rate = match parts.next() {
                None => DEFAULT_PCM_RATE,
                Some(r) => r
                    .parse::<u32>()
                    .ok()
                    .filter(|r| (1000..=192_000).contains(r))
                    .ok_or_else(|| HintError::Pcm(lower.clone()))?,
            };
            let channels = match parts.next() {
                None => 1,
                Some(c) => {
                    c.parse::<u8>().ok().filter(|c| (1..=8).contains(c)).ok_or_else(|| HintError::Pcm(lower.clone()))?
                }
            };
            if parts.next().is_some() {
                return Err(HintError::Pcm(lower));
            }
            return Ok(Self::RawPcm { kind, rate, channels });
        }
        if parts.next().is_some() {
            return Err(HintError::Unknown(lower));
        }
        Ok(match name {
            "mpegts" | "ts" | "mpeg-ts" => Self::MpegTs { stride: 188 },
            "m2ts" => Self::MpegTs { stride: 192 },
            "h264" | "avc" => Self::H264,
            "hevc" | "h265" => Self::H265,
            "adts" | "aac" => Self::Adts,
            "wav" => Self::Wav,
            "y4m" | "yuv4mpeg" => Self::Y4m,
            "flv" => Self::Flv,
            "mjpeg" | "jpeg" => Self::Mjpeg,
            "mpjpeg" | "multipart" => Self::MultipartJpeg,
            _ => return Err(HintError::Unknown(lower)),
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MpegTs { stride } if *stride != 188 => write!(f, "mpegts/{stride}"),
            Self::RawPcm { rate, channels, .. } => write!(f, "{}/{rate}/{channels}", self.name()),
            other => f.write_str(other.name()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_read_back() {
        for text in ["mpegts", "h264", "hevc", "adts", "wav", "y4m", "flv", "mjpeg", "mpjpeg", "pcmu", "pcma", "l16"] {
            let format = Format::parse_hint(text).unwrap();
            assert_eq!(format.name(), text);
            assert_eq!(Format::parse_hint(&format.to_string()).unwrap(), format, "{text}");
        }
    }

    #[test]
    fn aliases_and_case() {
        assert_eq!(Format::parse_hint("HEVC").unwrap(), Format::H265);
        assert_eq!(Format::parse_hint(" AAC ").unwrap(), Format::Adts);
        assert_eq!(Format::parse_hint("m2ts").unwrap(), Format::MpegTs { stride: 192 });
        assert_eq!(Format::parse_hint("mulaw").unwrap().name(), "pcmu");
    }

    #[test]
    fn pcm_takes_rate_and_channels() {
        assert_eq!(
            Format::parse_hint("l16/16000/2").unwrap(),
            Format::RawPcm { kind: PcmKind::L16, rate: 16_000, channels: 2 }
        );
        assert_eq!(
            Format::parse_hint("pcma").unwrap(),
            Format::RawPcm { kind: PcmKind::Alaw, rate: DEFAULT_PCM_RATE, channels: 1 }
        );
        for bad in ["l16/0", "l16/999", "l16/8000/0", "l16/8000/9", "l16/8000/1/1", "pcmu/x"] {
            assert!(matches!(Format::parse_hint(bad), Err(HintError::Pcm(_))), "{bad}");
        }
        assert!(Format::parse_hint("l16/8000").unwrap().hint_only());
        assert!(!Format::H264.hint_only());
    }

    #[test]
    fn unknown_names_and_long_text_are_refused() {
        for bad in ["", "mp4", "h264/1", "mpegts/188", &"x".repeat(500)] {
            assert!(matches!(Format::parse_hint(bad), Err(HintError::Unknown(_))), "{bad:.20}");
        }
        let HintError::Unknown(shown) = Format::parse_hint(&"y".repeat(500)).unwrap_err() else { panic!() };
        assert!(shown.len() <= 16);
    }

    #[test]
    fn pcm_forms_share_a_family() {
        assert_eq!(Format::parse_hint("pcmu").unwrap().family(), "pcm");
        assert_eq!(Format::parse_hint("l16").unwrap().family(), "pcm");
        assert_eq!(Format::H264.family(), "h264");
    }
}
