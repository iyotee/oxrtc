//! The `mjpeg` camera: an MJPEG stream address, an entry domain of Home
//! Assistant 2026.11.3 that go2rtc does not import.
//!
//! Verified against `components/mjpeg/camera.py`: the entry keeps everything
//! in `options` (`mjpeg_url`, `still_image_url`, `username`, `password`,
//! `authentication`, `verify_ssl`; lines 49-54), and `stream_source` (lines
//! 129-136) is the `mjpeg_url` with the user name and the password put in
//! whenever each is set, replacing what the URL had. `authentication` (basic
//! or digest) only picks how the integration answers a challenge: the HTTP
//! client of oxrtc answers whichever the camera asks for, so it is not copied.

use oxrtc_core::spec::SourceSpec;

use super::Built;
use super::url::{scheme, with_fragment, with_userinfo};
use crate::files::{ConfigEntry, Shape};

pub(super) fn build(entry: &ConfigEntry) -> Built {
    let Some(address) = entry.text("mjpeg_url") else {
        return Built::Unsupported("the entry has no mjpeg_url".to_owned());
    };
    let mut url = address.trim().to_owned();
    let user = entry.text("username");
    let password = entry.text("password");
    if user.is_some() || password.is_some() {
        url = with_userinfo(&url, user, password);
    }
    if entry.advanced_flag("verify_ssl") == Some(false) && scheme(&url).as_deref() == Some("https") {
        url = with_fragment(&url, "insecure", "");
    }
    match SourceSpec::parse(&url) {
        Ok(spec) => Built::Static { spec, shape: Shape::Stream },
        Err(error) => Built::Unsupported(format!("the mjpeg_url of the entry is not a usable source ({error})")),
    }
}
