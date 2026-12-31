//! What a `stream.y4m` request asks of the picture (F16 FFRAW3): data the API
//! reads from the query and the FFmpeg side turns into arguments.
//!
//! A YUV4MPEG2 file has no timestamps: a reader takes the header's rate for
//! every frame. So the file is made constant rate, which is also what bounds
//! its size (1080p of one byte a pixel at 15 a second is 31 MB/s, where a
//! camera's own 25 or 30 a second would be 52 to 62).

use crate::jpeg::Shape;

/// The pixel formats of the file: go2rtc's templates `raw/gray8` and
/// `raw/yuv420p`, `raw/yuv422p`, `raw/yuv444p` (its `raw` template keeps the
/// camera's own, which a reader cannot know).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PixelFormat {
    /// One byte a pixel, the luma only (`Cmono`).
    Gray8,
    /// 4:2:0, 1.5 bytes a pixel (`C420jpeg`).
    #[default]
    Yuv420p,
    /// 4:2:2, 2 bytes a pixel.
    Yuv422p,
    /// 4:4:4, 3 bytes a pixel.
    Yuv444p,
}

impl PixelFormat {
    /// Every format, in the order the documents list them.
    pub const ALL: [Self; 4] = [Self::Gray8, Self::Yuv420p, Self::Yuv422p, Self::Yuv444p];

    /// The value of the query's `format`, which is go2rtc's template name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == value)
    }

    /// Its name in the query.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gray8 => "gray8",
            Self::Yuv420p => "yuv420p",
            Self::Yuv422p => "yuv422p",
            Self::Yuv444p => "yuv444p",
        }
    }
}

/// `stream.y4m` readers at once, every address together: each is an FFmpeg
/// that decodes a camera (`ffmpeg.max_processes` bounds them too, whichever is
/// lower).
pub const MAX_READERS: usize = 64;
/// Readers one address keeps open at once: an analyser on one host reads every
/// camera of the server, as go2rtc (one process a raw source, any number of
/// readers) lets it.
pub const MAX_READERS_PER_IP: usize = 16;
/// The default rate of the file, pictures a second.
pub const DEFAULT_FPS: u32 = 15;
/// The default most pixels in a picture: 1920x1080.
pub const DEFAULT_MAX_PIXELS: u64 = 1920 * 1080;

/// The pictures a `stream.y4m` response is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawOptions {
    /// Size and turn, as `frame.jpeg`'s.
    pub shape: Shape,
    /// The pixel format, when the request names one; else 4:2:0, which a
    /// `raw` template of the configuration may change.
    pub format: Option<PixelFormat>,
    /// Pictures a second of the file (constant).
    pub fps: u32,
    /// Most pixels in a picture: a larger one is scaled down to it.
    pub max_pixels: u64,
}

impl Default for RawOptions {
    fn default() -> Self {
        Self::new(Shape::default())
    }
}

impl RawOptions {
    /// The defaults, in the `shape` asked.
    #[must_use]
    pub fn new(shape: Shape) -> Self {
        Self { shape, format: None, fps: DEFAULT_FPS, max_pixels: DEFAULT_MAX_PIXELS }
    }
}
