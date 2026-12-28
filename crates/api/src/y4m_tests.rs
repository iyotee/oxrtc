#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use axum::http::Uri;
use oxrtc_core::jpeg::Rotate;

use super::*;

fn asked(query: &str, limits: Limits) -> Result<RawOptions, String> {
    let uri: Uri = format!("/api/stream.y4m?src=cam&{query}").parse().unwrap();
    let query = Query::of(&uri).map_err(|_| "no query".to_owned())?;
    options(&query, limits).map(|(o, _)| o).map_err(|fail| format!("{fail:?}"))
}

#[test]
fn the_defaults_are_a_small_constant_rate_file() {
    let defaults = asked("", Limits::default()).unwrap();
    assert_eq!(defaults, RawOptions::default());
    assert_eq!((defaults.fps, defaults.max_pixels, defaults.format), (15, 1920 * 1080, None));
}

#[test]
fn the_query_names_a_format_a_rate_and_a_shape() {
    let options = asked("format=gray8&fps=5&width=320&rotate=90", Limits::default()).unwrap();
    assert_eq!(options.format, Some(PixelFormat::Gray8));
    assert_eq!(options.fps, 5);
    assert_eq!((options.shape.width, options.shape.height, options.shape.rotate), (Some(320), None, Rotate::Quarter));
    for name in ["gray8", "yuv420p", "yuv422p", "yuv444p"] {
        assert_eq!(asked(&format!("format={name}"), Limits::default()).unwrap().format, PixelFormat::parse(name));
    }
}

#[test]
fn the_default_rate_is_never_over_the_bound() {
    let low = Limits { max_fps: 5, ..Limits::default() };
    assert_eq!(asked("", low).unwrap().fps, 5);
    let high = Limits { max_fps: 60, ..Limits::default() };
    assert_eq!(asked("", high).unwrap().fps, 15);
    assert_eq!(asked("fps=60", high).unwrap().fps, 60);
}

#[test]
fn a_format_a_rate_or_a_size_that_is_not_allowed_is_a_400_that_names_what_to_do() {
    let limits = Limits { max_pixels: 640 * 480, max_fps: 30 };
    for (query, says) in [
        ("format=rgb24", "gray8, yuv420p"),
        ("format=GRAY8", "gray8"),
        ("fps=0", "api.y4m_max_fps"),
        ("fps=31", "api.y4m_max_fps"),
        ("fps=abc", "api.y4m_max_fps"),
        ("fps=-5", "api.y4m_max_fps"),
        ("fps=1.5", "api.y4m_max_fps"),
        ("width=1280&height=720", "api.y4m_max_pixels"),
    ] {
        let refused = asked(query, limits).unwrap_err();
        assert!(refused.contains("400") && refused.contains(says), "{query}: {refused}");
    }
    // One side alone is not over a bound: the picture is scaled down to it.
    assert!(asked("width=4000", limits).is_ok());
    assert!(asked("width=640&height=480", limits).is_ok());
}
