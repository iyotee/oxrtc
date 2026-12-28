#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_core::jpeg::{Rotate, Shape};
use oxrtc_core::raw_video::{PixelFormat, RawOptions};

use super::*;

#[test]
fn the_formats_are_go2rtcs_names() {
    for (name, format, ffmpeg) in [
        ("gray8", PixelFormat::Gray8, "gray"),
        ("yuv420p", PixelFormat::Yuv420p, "yuv420p"),
        ("yuv422p", PixelFormat::Yuv422p, "yuv422p"),
        ("yuv444p", PixelFormat::Yuv444p, "yuv444p"),
    ] {
        assert_eq!(PixelFormat::parse(name), Some(format));
        assert_eq!(format.as_str(), name);
        assert_eq!(pix_fmt(format), ffmpeg);
    }
    for other in ["", "rgb24", "GRAY8", "yuv420p10", "gray8 ", "yuv420p,x"] {
        assert_eq!(PixelFormat::parse(other), None, "{other:?}");
    }
}

#[test]
fn the_chain_is_the_rate_then_the_shape_then_the_cap() {
    let shape = Shape { width: Some(320), height: None, rotate: Rotate::Quarter };
    let chain = filters(&RawOptions { fps: 10, ..RawOptions::new(shape) });
    assert_eq!(chain[0], "fps=10");
    assert_eq!(&chain[1..3], ["scale=320:-1", "transpose=1"]);
    assert!(chain[3].starts_with("scale=w='if(gt(iw*ih,2073600),"), "{}", chain[3]);
    assert_eq!(chain.len(), 4);
    // No shape: the rate and the cap only.
    assert_eq!(filters(&RawOptions::default()).len(), 2);
}

#[test]
fn the_cap_quotes_its_commas_and_a_rate_of_zero_is_one() {
    let chain = filters(&RawOptions { fps: 0, max_pixels: 1000, ..RawOptions::default() });
    assert_eq!(chain[0], "fps=1");
    // The chain is joined by commas: the expression's own must be inside quotes.
    let cap = chain.last().unwrap();
    let unquoted: String = cap.split('\'').enumerate().filter(|(i, _)| i % 2 == 0).map(|(_, part)| part).collect();
    assert!(!unquoted.contains(','), "{cap}");
    assert!(cap.contains("gt(iw*ih,1000)"), "{cap}");
    // A cap smaller than a picture of 2x2 is a cap of 4 pixels.
    let tiny = filters(&RawOptions { max_pixels: 0, ..RawOptions::default() });
    assert!(tiny.last().unwrap().contains("gt(iw*ih,4)"));
}
