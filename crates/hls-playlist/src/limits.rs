//! The bounds a playlist is read within. A playlist is chosen by whoever runs
//! the origin: every one of these is a number a hostile one can reach, and each
//! has a test that hits it.

/// The largest playlist body read (go2rtc reads the body with `io.ReadAll`,
/// with no bound at all).
pub const MAX_PLAYLIST_BYTES: usize = 8 * 1024 * 1024;
/// The most segments of one media playlist.
pub const MAX_SEGMENTS: usize = 100_000;
/// The longest line, before variable expansion.
pub const MAX_LINE_BYTES: usize = 16 * 1024;
/// The most attributes of one tag.
pub const MAX_ATTRIBUTES: usize = 64;
/// The most `EXT-X-DATERANGE` tags of one playlist.
pub const MAX_DATERANGES: usize = 1000;
/// The most variants (and, separately, renditions) of one master.
pub const MAX_VARIANTS: usize = 1000;
/// The most variables one playlist defines.
pub const MAX_DEFINES: usize = 256;
/// The longest line once its variables are expanded.
pub const MAX_EXPANDED_LINE_BYTES: usize = 64 * 1024;
/// The most bytes variable expansion may produce in all, whatever the lines.
pub const MAX_EXPANDED_TOTAL_BYTES: usize = 32 * 1024 * 1024;
/// The most vendor markers (`EXT-X-CUE-OUT`, prefetch hints...) kept.
pub const MAX_MARKERS: usize = 10_000;
/// The most `EXT-X-PART`s of one playlist, in every segment together.
pub const MAX_PARTS: usize = 100_000;

/// The bounds one parse is held to. The defaults are the constants above;
/// a test lowers one to hit it without building a huge input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Body size.
    pub max_bytes: usize,
    /// Segments of a media playlist.
    pub max_segments: usize,
    /// One line, as written.
    pub max_line: usize,
    /// Attributes of one tag.
    pub max_attributes: usize,
    /// `EXT-X-DATERANGE` tags.
    pub max_dateranges: usize,
    /// Variants of a master, and renditions of a master.
    pub max_variants: usize,
    /// `EXT-X-DEFINE` variables.
    pub max_defines: usize,
    /// One line, after variables are substituted.
    pub max_expanded_line: usize,
    /// Everything variable substitution produces.
    pub max_expanded_total: usize,
    /// Vendor markers kept.
    pub max_markers: usize,
    /// `EXT-X-PART`s of a media playlist.
    pub max_parts: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_PLAYLIST_BYTES,
            max_segments: MAX_SEGMENTS,
            max_line: MAX_LINE_BYTES,
            max_attributes: MAX_ATTRIBUTES,
            max_dateranges: MAX_DATERANGES,
            max_variants: MAX_VARIANTS,
            max_defines: MAX_DEFINES,
            max_expanded_line: MAX_EXPANDED_LINE_BYTES,
            max_expanded_total: MAX_EXPANDED_TOTAL_BYTES,
            max_markers: MAX_MARKERS,
            max_parts: MAX_PARTS,
        }
    }
}
