//! Why a playlist is refused. Every reason is a fixed text: nothing of the
//! input (a URI carries a token, a playlist may be hostile) is ever echoed.

/// A playlist that cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Not a playlist at all; the reason names what it looks like instead.
    #[error("not an HLS playlist: {0}")]
    NotPlaylist(&'static str),
    /// An IPTV channel list (`EXTINF` with `tvg-*` or `group-title`).
    #[error("a channel list, not an HLS playlist")]
    ChannelList,
    /// Larger than the body limit.
    #[error("playlist larger than {limit} bytes")]
    TooLarge {
        /// The limit that was hit.
        limit: usize,
    },
    /// A line that cannot be read.
    #[error("line {line}: {reason}")]
    Line {
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        reason: &'static str,
    },
    /// A count limit was hit.
    #[error("more than {limit} {what}")]
    Limit {
        /// What was counted.
        what: &'static str,
        /// The limit that was hit.
        limit: usize,
    },
    /// Media tags and multivariant tags in one playlist.
    #[error("segments and variants in one playlist")]
    Mixed,
    /// A `{$name}` that no `EXT-X-DEFINE` defines.
    #[error("line {line}: a variable that is not defined")]
    UndefinedVariable {
        /// 1-based line number.
        line: usize,
    },
    /// Variable expansion past its bound.
    #[error("line {line}: variable expansion is too large")]
    VariableBomb {
        /// 1-based line number.
        line: usize,
    },
}

impl ParseError {
    /// A line that cannot be read.
    pub(crate) const fn line(line: usize, reason: &'static str) -> Self {
        Self::Line { line, reason }
    }
}
