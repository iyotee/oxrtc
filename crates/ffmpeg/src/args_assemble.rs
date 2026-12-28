//! The pieces of an argument vector and how they are put together, with an
//! engine's changes or without (F16 FFHW3).
//!
//! go2rtc keeps the pieces (`Args.Input`, `Codecs`, `Filters`, `Output`) until
//! the end and rewrites them for `#hardware` before it joins them. [`Recipe`]
//! is that: [`plan`](crate::args::plan) cuts the source into pieces once, joins
//! them for software, and a source that asks for an engine keeps the pieces, so
//! the engine chosen when the run starts (the probe is asked then, never at
//! build) is joined in without reading the source again.

use std::collections::BTreeMap;

use oxrtc_core::SpecError;

use crate::filters::chain::FilterChain;
use crate::hardware::transform;
use crate::hardware::{Codec, Engine, Request};

/// An argument vector and where the output URL stands in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assembled {
    pub(crate) args: Vec<String>,
    pub(crate) output_slots: Vec<usize>,
}

/// The pieces of a source that `#hardware` changes, and the table of the
/// templates it changes them with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recipe {
    pub(crate) global: Vec<String>,
    pub(crate) input: Vec<String>,
    /// The encoder lines, as text: the multi-codec mapping works on the text.
    pub(crate) codecs: Vec<String>,
    pub(crate) filters: FilterChain,
    pub(crate) output: Vec<String>,
    /// `-threads` for x264 ([`crate::x264`]).
    pub(crate) threads: String,
    /// Several `#video=` or `#audio=` (go2rtc's multi-codec mode).
    pub(crate) multi: bool,
    /// The output is on FFmpeg's standard output, with no `{output}`.
    pub(crate) pipe: bool,
    /// What `#hardware` asked for, when it did.
    pub(crate) request: Option<Request>,
    /// The software encoders of `codecs` an engine can replace: the line and
    /// the codec (go2rtc: the second word of the line is `libx264`, `libx265`
    /// or `mjpeg`).
    video: Vec<(usize, Codec)>,
    /// The line of each engine for each of those codecs: the templates
    /// `<codec>/<engine>`, `h264/cuda`.
    lines: BTreeMap<(Codec, Engine), String>,
}

impl Recipe {
    /// The pieces of a source, and for `request` the templates of the
    /// engines that may replace its software encoders.
    pub(crate) fn new(
        pieces: Pieces,
        request: Option<Request>,
        template: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, SpecError> {
        let mut video = Vec::new();
        let mut lines = BTreeMap::new();
        if request.is_some() {
            for (at, line) in pieces.codecs.iter().enumerate() {
                let Some(codec) = software_codec(line) else { continue };
                video.push((at, codec));
                for engine in Engine::ALL.into_iter().skip(1) {
                    if let Some(text) = template(&format!("{codec}/{engine}")) {
                        // Read now: a template of the operator's that does not split is
                        // refused at build, not when the engine is chosen.
                        crate::split::quote_split(&text)
                            .map_err(|e| SpecError::Invalid(format!("ffmpeg: the template {codec}/{engine}: {e}")))?;
                        lines.insert((codec, engine), text);
                    }
                }
            }
        }
        let Pieces { global, input, codecs, filters, output, threads, multi, pipe } = pieces;
        Ok(Self { global, input, codecs, filters, output, threads, multi, pipe, request, video, lines })
    }

    /// The codec an engine would encode, the first of the source's.
    pub(crate) fn codec(&self) -> Option<Codec> {
        self.video.first().map(|&(_, codec)| codec)
    }

    /// The first codec of the source that `engine` has no template for: the
    /// source then stays in software (go2rtc writes an empty encoder line).
    pub(crate) fn lacks(&self, engine: Engine) -> Option<Codec> {
        self.video.iter().map(|&(_, codec)| codec).find(|codec| !self.lines.contains_key(&(*codec, engine)))
    }

    /// The pieces joined for `engine`: [`Engine::Software`] (or an engine
    /// that lacks a template for one of the codecs) is the source as written.
    pub(crate) fn assemble(&self, engine: Engine) -> Result<Assembled, SpecError> {
        let mut codecs = self.codecs.clone();
        let mut filters = self.filters.clone();
        let mut prefix = Vec::new();
        if engine != Engine::Software
            && self.lacks(engine).is_none()
            && let Some(first) = self.codec()
        {
            prefix = transform::apply(engine, first, &mut filters);
            for &(at, codec) in &self.video {
                if let (Some(slot), Some(line)) = (codecs.get_mut(at), self.lines.get(&(codec, engine))) {
                    line.clone_into(slot);
                }
            }
        }
        if self.multi {
            crate::args::map_each_codec(&mut codecs);
        }
        let mut args = self.global.clone();
        args.extend(prefix);
        args.extend(self.input.iter().cloned());
        for codec in &codecs {
            args.extend(crate::args::split(codec)?);
        }
        if !filters.is_empty() {
            args.push("-vf".into());
            args.push(filters.join());
        }
        let threads = crate::x264::threads_unless_said_as(&args, &self.output, &self.threads);
        args.extend(threads);
        let output_start = args.len();
        args.extend(self.output.iter().cloned());
        let output_slots: Vec<usize> = (output_start..args.len())
            .filter(|&i| args.get(i).is_some_and(|a| a.contains(crate::args::OUTPUT)))
            .collect();
        if output_slots.is_empty() && !self.pipe {
            return Err(SpecError::Invalid("ffmpeg: the output template has no {output}".into()));
        }
        Ok(Assembled { args, output_slots })
    }
}

/// What [`Recipe::new`] takes: the pieces, already split.
pub(crate) struct Pieces {
    pub(crate) global: Vec<String>,
    pub(crate) input: Vec<String>,
    pub(crate) codecs: Vec<String>,
    pub(crate) filters: FilterChain,
    pub(crate) output: Vec<String>,
    pub(crate) threads: String,
    pub(crate) multi: bool,
    pub(crate) pipe: bool,
}

/// go2rtc's test of a line `MakeHardware` may replace: ten bytes at least
/// (`-c:v mjpeg` is skipped as short), and the second word names a software
/// encoder.
fn software_codec(line: &str) -> Option<Codec> {
    if line.len() < 10 {
        return None;
    }
    match line.split(' ').nth(1)? {
        "libx264" => Some(Codec::H264),
        "libx265" => Some(Codec::H265),
        "mjpeg" => Some(Codec::Mjpeg),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go2rtcs_test_of_a_line_it_may_replace() {
        assert_eq!(software_codec("-c:v libx264 -g 50"), Some(Codec::H264));
        assert_eq!(software_codec("-codec:v libx265 -g:v 30"), Some(Codec::H265));
        // go2rtc skips a short line, so its own `mjpeg` template ("-c:v mjpeg",
        // ten bytes) is replaced and "-c:v copy", "-c copy" are not.
        assert_eq!(software_codec("-c:v mjpeg"), Some(Codec::Mjpeg));
        assert_eq!(software_codec("-c:v copy"), None);
        assert_eq!(software_codec("-c copy"), None);
        assert_eq!(software_codec("-b:v 1M -maxrate 1M -bufsize 1M"), None);
        assert_eq!(software_codec("-c:v h264_nvenc -g 50"), None);
    }
}
