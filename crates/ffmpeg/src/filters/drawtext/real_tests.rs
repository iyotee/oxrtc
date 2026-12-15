//! `drawtext` on the real FFmpeg: what the builder writes is what FFmpeg reads,
//! with no warning, on every name, function and conversion the tables offer; and
//! what it refuses is what the raw form of go2rtc lets through (measured here).
//! Skipped without FFmpeg (`OXRTC_FFMPEG`); `OXRTC_NO_SKIP` makes the skip a failure.

use std::process::{Command, Stdio};

use super::*;
use crate::hardware::real_ffmpeg;

const WIDTH: usize = 320;
const HEIGHT: usize = 120;

/// What one run of FFmpeg gave: its success, the RGB24 picture, its warnings.
struct Run {
    ok: bool,
    picture: Vec<u8>,
    said: String,
}

impl Run {
    /// Pixels that are not black.
    fn lit(&self) -> usize {
        self.picture.chunks(3).filter(|p| p.iter().any(|b| *b != 0)).count()
    }

    /// Pixels whose red is high and green low.
    fn red(&self) -> usize {
        self.picture.chunks(3).filter(|p| matches!(p, [r, g, b] if *r > 200 && *g < 60 && *b < 60)).count()
    }
}

/// One black frame with `graph` applied, warnings included.
fn render(ffmpeg: &std::path::Path, graph: &str) -> Run {
    let source = format!("color=c=black:s={WIDTH}x{HEIGHT}:r=1:d=1,format=rgb24");
    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "warning", "-f", "lavfi", "-i", &source, "-vf", graph])
        .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdin(Stdio::null())
        .output()
        .expect("FFmpeg starts");
    Run {
        ok: output.status.success(),
        picture: output.stdout,
        said: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// FFmpeg and a font, or `None` after saying why the test skips.
fn setup() -> Option<(std::path::PathBuf, FontSet)> {
    let ffmpeg = real_ffmpeg()?;
    let fonts = FontSet::system();
    if fonts.default_file().is_none() {
        crate::skip("no system font among the usual places");
        return None;
    }
    Some((ffmpeg, fonts))
}

/// Whether this FFmpeg's `drawtext` has the option (`text_align` came with 7.0
/// and `y_align` after 5.1: a build older than that answers "Option not found",
/// FFmpeg's own error, and those values are left out of the run).
fn offers(ffmpeg: &std::path::Path, option: &str) -> bool {
    let output = Command::new(ffmpeg).args(["-hide_banner", "-h", "filter=drawtext"]).output().expect("FFmpeg starts");
    String::from_utf8_lossy(&output.stdout).lines().any(|line| line.split_whitespace().next() == Some(option))
}

/// A value read, rendered, and held to what a good filter does: it runs, it
/// says nothing, and it draws something.
fn draws(ffmpeg: &std::path::Path, fonts: &FontSet, value: &str) -> Run {
    let drawn = DrawText::parse(value, fonts).unwrap_or_else(|e| panic!("{value}: {e}"));
    let filter = drawn.filter();
    let run = render(ffmpeg, &filter);
    assert!(run.ok && run.said.trim().is_empty(), "{value}\n{filter}\n{}", run.said);
    assert_eq!(run.picture.len(), WIDTH * HEIGHT * 3, "{value}");
    assert!(run.lit() > 0, "{value} drew nothing: {filter}");
    run
}

#[test]
fn usual_values_render_without_a_word_from_ffmpeg() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    for value in [
        "fontcolor=white",
        "fontcolor=white:fontsize=12",
        "x=2:y=2:fontsize=12:fontcolor=white:box=1:boxcolor=black",
        "fontcolor=white:text=Hello",
        "fontcolor=white:text='Hello, world; [1]'",
        "fontcolor=white:text=it\\\\\\'s",
        "fontcolor=white:text='a\\\\b'",
        "fontcolor=white:text=100%",
        "fontcolor=white:text='%{n} %{frame_num} %{pts} %{pts\\:hms} %{pts\\:flt}'",
        "fontcolor=white:text='%{localtime} %{gmtime}'",
        "fontcolor=white:text='%{localtime\\:%H\\:%M\\:%S}'",
        "fontcolor=white:text='%{localtime\\:%H\\\\\\:%M\\\\\\:%S}'",
        "fontcolor=white:text='%{gmtime\\:%Y-%m-%d %a %b}'",
        "fontcolor=white:x=(w-tw)/2:y=h-th-10",
        "fontcolor=white:x=min(10\\,w):y=max(5\\,h/10)",
        "fontcolor=white@0.5:box=1:boxcolor=#ff0000@0.4:boxborderw=4|8",
        "fontcolor=#00ff00:borderw=2:bordercolor=blue:shadowx=2:shadowy=2:shadowcolor=black@0.5",
        "fontcolor=white:line_spacing=4:text_align=center+middle:boxw=200:boxh=60",
        "fontcolor=white:alpha=if(lt(t\\,2)\\,1\\,0.5)",
        "fontcolor=white:y_align=baseline:y=h/2:tabsize=2:text_shaping=0",
        "fontcolor=white:expansion=none:text='100% %{n}'",
    ] {
        if ["text_align", "y_align"].iter().any(|option| value.contains(option) && !offers(&ffmpeg, option)) {
            continue;
        }
        draws(&ffmpeg, &fonts, value);
    }
}

#[test]
fn every_name_function_and_conversion_of_the_tables_is_read_by_ffmpeg() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    // Each position name, in x and in y.
    for name in keys::POSITION {
        draws(&ffmpeg, &fonts, &format!("fontcolor=white:x=0*{name}:y=0*{name}:text=x"));
    }
    for name in keys::TIME {
        draws(&ffmpeg, &fonts, &format!("fontcolor=white:alpha=if(gte({name}\\,0)\\,1\\,0):text=x"));
    }
    // Each function with its fewest arguments and its most.
    for (name, least, most) in expr::FUNCTIONS {
        for count in [least, most] {
            let call = format!("{name}({})", vec!["1"; count].join(","));
            let value = format!("fontcolor=white:x={}:text=x", call.replace(',', "\\,"));
            draws(&ffmpeg, &fonts, &value);
        }
    }
    // Each strftime conversion draws something: all of them are tried, and the
    // ones this FFmpeg's C library does not know (they print nothing) are listed.
    let mut silent = String::new();
    for conversion in text::CONVERSIONS.chars().chain(text::EXPANDED.iter().map(|(c, _)| *c)) {
        let value = format!("fontcolor=white:text='%{{localtime\\:%{conversion}}}'");
        let run = render(&ffmpeg, &DrawText::parse(&value, &fonts).unwrap().filter());
        assert!(run.ok && run.said.trim().is_empty(), "%{conversion}: {}", run.said);
        if run.lit() == 0 {
            silent.push(conversion);
        }
    }
    assert_eq!(silent, "", "conversions that draw nothing on this FFmpeg");
}

#[test]
fn every_colour_name_is_one_of_ffmpegs() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    // One graph of all the names: a name FFmpeg does not know fails the run.
    let filters: Vec<String> = color::NAMES
        .iter()
        .map(|name| {
            let value = format!("fontcolor={name}:boxcolor={name}@0.5:bordercolor={name}:shadowcolor={name}:text=x");
            DrawText::parse(&value, &fonts).unwrap().filter()
        })
        .collect();
    let run = render(&ffmpeg, &filters.join(","));
    assert!(run.ok && run.said.trim().is_empty(), "{}", run.said);
    // The forms of hex.
    draws(&ffmpeg, &fonts, "fontcolor=#FFFFFF");
    draws(&ffmpeg, &fonts, "fontcolor=0xFFFFFF80");
}

/// The same picture as the value pasted into the filter graph the way go2rtc
/// pastes it, for a value that has no clock.
#[test]
fn the_picture_is_go2rtcs_for_the_values_in_the_table() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    let font = FontSet::argument(fonts.default_file().unwrap());
    // The raw graph needs the colon of a Windows path written for both levels.
    let raw_font = font.replace(':', "\\\\:");
    for value in [
        "fontsize=18:fontcolor=white:text='Hello, world'",
        "x=10:y=20:fontsize=24:fontcolor=yellow:box=1:boxcolor=red@0.5:boxborderw=6:text=Camera 3",
        "fontcolor=white:fontsize=20:x=(w-tw)/2:y=h-th-5:text='%{n} frames'",
    ] {
        let theirs = render(&ffmpeg, &format!("drawtext=fontfile={raw_font}:{value}"));
        let ours = render(&ffmpeg, &DrawText::parse(value, &fonts).unwrap().filter());
        assert!(theirs.ok && ours.ok, "{value}\n{}\n{}", theirs.said, ours.said);
        assert!(ours.lit() > 0, "{value}");
        assert!(theirs.picture == ours.picture, "{value} does not draw the same picture");
    }
}

/// What the plan measured on go2rtc's form, run here: the raw value reads a
/// file onto the picture and continues the graph; the builder refuses both.
#[test]
fn what_the_raw_form_lets_through_is_refused() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    let font = FontSet::argument(fonts.default_file().unwrap());
    let raw_font = font.replace(':', "\\\\:");
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "SECRET FILE CONTENT").unwrap();
    let secret = secret.to_string_lossy().replace('\\', "/").replace(':', "\\\\:");

    let plain = render(&ffmpeg, &format!("drawtext=fontfile={raw_font}:fontcolor=white:text=x"));
    let raw = render(&ffmpeg, &format!("drawtext=fontfile={raw_font}:fontcolor=white:textfile={secret}"));
    assert!(raw.ok, "{}", raw.said);
    assert!(raw.lit() > plain.lit() * 4, "the raw form should draw the file ({} against {})", raw.lit(), plain.lit());
    let value = format!("fontcolor=white:textfile={secret}");
    assert!(matches!(DrawText::parse(&value, &fonts), Err(DrawTextError::Refused(..))));

    let sneaky = format!("drawtext=fontfile={raw_font}:text=x,drawbox=x=0:y=0:w=320:h=120:color=red:t=fill");
    assert!(render(&ffmpeg, &sneaky).red() > 10_000, "the raw form should paint the picture");
    assert!(matches!(
        DrawText::parse("text=x,drawbox=x=0:y=0:w=320:h=120:color=red:t=fill", &fonts),
        Err(DrawTextError::Syntax(SyntaxError::GraphDelimiter(',')))
    ));
    // Escaped, the same characters are only text, and nothing is painted.
    let tame = draws(&ffmpeg, &fonts, "fontcolor=white:text=x\\,drawbox=x=0\\:y=0");
    assert_eq!(tame.red(), 0);
}

#[test]
fn white_space_at_the_end_of_a_value_survives_both_levels() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    let boxed = |text: &str| {
        let options =
            format!("fontcolor=white:box=1:boxcolor=red:boxborderw=0:fontsize=40:text={}", escape::option_value(text));
        let value = escape::graph_text(&options);
        draws(&ffmpeg, &fonts, &value).red()
    };
    assert!(boxed("Hello    ") > boxed("Hello"), "a trailing space must widen the box");
    assert!(boxed("    Hello") > boxed("Hello"), "a leading space must widen the box");
}

#[test]
fn the_default_text_is_the_timestamp() {
    let Some((ffmpeg, fonts)) = setup() else { return };
    let run = draws(&ffmpeg, &fonts, "fontcolor=white:fontsize=20");
    let year = draws(&ffmpeg, &fonts, "fontcolor=white:fontsize=20:text=x");
    assert!(run.lit() > year.lit(), "a date and a time are wider than one letter");
}
