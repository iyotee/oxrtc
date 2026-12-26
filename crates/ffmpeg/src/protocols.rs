//! The protocols and demuxers FFmpeg may use for each kind of input (F16
//! FFIN3), as `-protocol_whitelist` and `-format_whitelist`.
//!
//! go2rtc 1.9.15 gives FFmpeg its default, which is every protocol of the
//! build for a local file and, for a network input, a list that holds `rtp`,
//! `udp` and `data` (measured on FFmpeg 8.0.1: an HLS playlist over HTTP that
//! names `file:///...` is refused by that default, one that names `tcp://` is
//! not). A playlist, a redirect or a list FFmpeg reads names more inputs than
//! the one the operator wrote; these lists say what those may be.
//!
//! A local playlist is the one thing a whitelist of protocols cannot hold
//! (measured on FFmpeg 8.0.1, `file,crypto` allowed): an HLS playlist whose
//! segment is `../secret.ts` or an absolute path reads it. So a local file is
//! also limited to the demuxers of single files ([`FILE_DEMUXERS`]), which
//! leaves out `hls`, `dash`, `concat`, `image2` (a pattern names its
//! neighbours), `sdp`, `rtsp` and `lavfi`.

use crate::paths::ReadFile;

/// An RTSP input (a camera, or a stream of this server read by name): the
/// RTP media over UDP or TCP, TLS for `rtsps`, SRTP.
pub const RTSP: &str = "rtsp,rtsps,rtp,srtp,udp,tcp,tls,crypto";
/// An HTTP input (a file, an MJPEG or MPEG-TS stream, an HLS playlist and its
/// segments): HTTP, TLS and the sockets under them, nothing else.
pub const HTTP: &str = "http,https,tcp,tls,crypto";
/// A local file; `crypto` for an encrypted segment of a file FFmpeg already
/// accepted.
pub const FILE: &str = "file,crypto";

/// The demuxers a local file may be read with: containers and raw streams of
/// one file each. A name that holds several (`mov,mp4,m4a,3gp,3g2,mj2`) is
/// matched by any of them (measured).
pub const FILE_DEMUXERS: &str = "mov,matroska,mpegts,mpeg,avi,flv,asf,ogg,flac,wav,mp3,aac,ac3,eac3,dts,h264,\
hevc,m4v,mjpeg,mpegvideo,ivf,yuv4mpegpipe,mxf,dv,amr,w64,aiff,au,caf,wv,ape";

/// What an input is, for the lists above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputKind {
    Rtsp,
    Http,
}

impl InputKind {
    /// The kind of the input URL `url`; `None` for one nothing here takes.
    pub(crate) fn of_url(url: &str) -> Option<Self> {
        let (scheme, _) = url.split_once("://")?;
        match scheme.to_ascii_lowercase().as_str() {
            "rtsp" | "rtsps" => Some(Self::Rtsp),
            "http" | "https" => Some(Self::Http),
            _ => None,
        }
    }

    /// The `-protocol_whitelist` of the kind.
    pub(crate) fn protocols(self) -> &'static str {
        match self {
            Self::Rtsp => RTSP,
            Self::Http => HTTP,
        }
    }
}

/// `input` (the part of the command line before and including `-i {input}`)
/// with the kind's protocol whitelist in front, unless the input already says
/// one: a template of the file is the operator's own, and FFmpeg takes the
/// last of a repeated option, so ours must not hide theirs.
pub(crate) fn guard(kind: InputKind, input: &str) -> String {
    if input.split_whitespace().any(|word| word == "-protocol_whitelist") {
        return input.to_owned();
    }
    format!("-protocol_whitelist {} {input}", kind.protocols())
}

/// The input arguments of a checked local file: the protocol and demuxer
/// whitelists and `-i file:<path>`.
pub fn file_input(file: &ReadFile) -> Vec<String> {
    ["-protocol_whitelist", FILE, "-format_whitelist", FILE_DEMUXERS, "-i", file.argument()].map(String::from).into()
}

#[cfg(test)]
#[path = "protocols_tests.rs"]
mod tests;
