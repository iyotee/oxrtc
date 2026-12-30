//! Why a stream of FLV tags stops being read. No variant carries a byte of the
//! stream: these are logged.

use oxrtc_core::MediaKind;

/// A stream that cannot be read any further.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlvError {
    /// The first three bytes are not `FLV`.
    #[error("not an FLV stream: wrong signature")]
    BadSignature,
    /// The header says something no FLV does.
    #[error("bad FLV header: {0}")]
    BadHeader(&'static str),
    /// Many tags in a row of a type FLV does not define: the reader has lost
    /// its place, and nothing in the format says where the next tag starts.
    #[error("lost sync: {0} tags in a row of an unknown type")]
    LostSync(u32),
    /// The only codecs the stream offers are ones this reader does not carry.
    #[error("{0}")]
    Unsupported(Refusal),
    /// A track of the stream changed codec after it was announced; a
    /// subscriber cannot follow, the source must reconnect.
    #[error("the {} codec changed in the middle of the stream", .0.as_str())]
    CodecChanged(MediaKind),
}

/// A codec the stream carries and this reader names and refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unsupported FLV {} codec: {name}", .kind.as_str())]
pub struct Refusal {
    /// Video or audio.
    pub kind: MediaKind,
    /// What the codec is called ("VP6", "Nellymoser", "unknown id").
    pub name: &'static str,
}
