//! `#raw=` and `#input=` given as arguments in the source itself (F16 FFRAW2).
//!
//! A value is a template of the file first (D6: the operator wrote it, it is
//! free text), the built-in layouts next (`#raw=` only, in `args.rs`), and
//! otherwise inline arguments, which go through [`Checker`]'s table. A value
//! that is one bare word is a template name that is not there, and says so.

use oxrtc_core::SpecError;

use crate::rawargs::{Checker, RawError, join};
use crate::templates::Templates;

fn invalid(message: String) -> SpecError {
    SpecError::Invalid(message)
}

/// Whether `value` reads as one template's name rather than as arguments.
fn is_a_name(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-') && !value.contains([' ', '\t', '\r', '\n', '{', '"', '\''])
}

fn refusal(fragment: &str, error: &RawError) -> SpecError {
    invalid(format!(
        "ffmpeg: #{fragment}: {error}; anything else goes in a template of the ffmpeg: section, named by the fragment"
    ))
}

/// The arguments of `#raw=<value>`, as a text of the plan's, and the video
/// filter chain an inline value carries, taken out of it (see
/// [`take_video_filter`]).
pub(crate) fn raw(templates: &Templates, value: &str) -> Result<(String, Option<String>), SpecError> {
    if let Some(template) = templates.get(value) {
        return Ok((template.to_owned(), None));
    }
    if is_a_name(value) {
        return Err(invalid(format!("ffmpeg: no template named {:?}", crate::args::shown(value))));
    }
    let mut tokens = Checker::new().raw(value).map_err(|e| refusal("raw", &e))?;
    let chain = take_video_filter(&mut tokens);
    let text = join(&tokens).ok_or_else(|| invalid("ffmpeg: #raw: an argument holds both kinds of quote".into()))?;
    Ok((text, chain))
}

/// The input template of `#input=<value>`.
pub(crate) fn input(templates: &Templates, value: &str) -> Result<String, SpecError> {
    if let Some(template) = templates.get(value) {
        return Ok(template.to_owned());
    }
    if is_a_name(value) {
        return Err(invalid(format!("ffmpeg: no template named {:?}", crate::args::shown(value))));
    }
    let tokens = Checker::new().input(value).map_err(|e| refusal("input", &e))?;
    join(&tokens).ok_or_else(|| invalid("ffmpeg: #input: an argument holds both kinds of quote".into()))
}

/// A `-vf <chain>` in inline arguments joins the plan's own filters
/// (`#width=`, `#rotate=`, a layout) after them, instead of standing beside
/// them: FFmpeg keeps the last `-vf` it reads and drops the others without a
/// word, which is what go2rtc's line does to the one that comes first.
fn take_video_filter(tokens: &mut Vec<String>) -> Option<String> {
    let at = tokens.iter().position(|t| t == "-vf")?;
    let chain = tokens.get(at + 1)?.clone();
    tokens.drain(at..=at + 1);
    Some(chain)
}
