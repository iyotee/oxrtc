//! The mirrored and turned camera layouts Home Assistant writes (D6, narrowed).
//!
//! Home Assistant's go2rtc integration sets a camera whose orientation the
//! user changed as `ffmpeg:<camera>#video=h264#audio=copy#raw=-vf hflip`
//! (and `-vf vflip`, `-vf transpose=2,vflip`, `-vf transpose=1,vflip`):
//! `#raw` there is FFmpeg text, which go2rtc runs as it comes. Here `#raw`
//! names a template (D6), so those strings were refused and a mirrored camera
//! did not play.
//!
//! The exact strings Home Assistant writes, and the same few written the
//! other ways round, are built in as templates: each is a fixed filter chain
//! this module holds, and any other text after `#raw=` is still a template
//! name that must exist. No argument of a source is ever passed to FFmpeg.
//! A chain joins the `-vf` of `#width`, `#height` and `#rotate` instead of
//! beside it (go2rtc's `-vf` of `#raw` and its `-vf` of a `#rotate` are
//! two options, of which FFmpeg keeps the last, which is why Home Assistant
//! writes `#rotate` and `#raw` apart).

/// What a `#raw=` value is when it is one of the built-in layouts: the filter
/// chain it stands for.
const LAYOUTS: &[(&str, &str)] = &[
    ("-vf hflip", "hflip"),
    ("-vf vflip", "vflip"),
    ("-vf transpose=1", "transpose=1"),
    ("-vf transpose=2", "transpose=2"),
    ("-vf transpose=2,vflip", "transpose=2,vflip"),
    ("-vf transpose=1,vflip", "transpose=1,vflip"),
    ("-vf hflip,vflip", "hflip,vflip"),
    ("-vf vflip,hflip", "vflip,hflip"),
    ("-vf transpose=1,hflip", "transpose=1,hflip"),
    ("-vf transpose=2,hflip", "transpose=2,hflip"),
];

/// The filter chain of a built-in layout, written exactly as Home Assistant
/// writes it (or one of the other listed spellings), else `None`.
pub(crate) fn layout(raw: &str) -> Option<&'static str> {
    LAYOUTS.iter().find(|(text, _)| *text == raw).map(|(_, chain)| *chain)
}

/// The values `#raw=` takes without a template of that name, for the
/// documents and their test.
pub fn layouts() -> impl Iterator<Item = &'static str> {
    LAYOUTS.iter().map(|(text, _)| *text)
}

#[cfg(test)]
#[path = "orientation_tests.rs"]
mod tests;
