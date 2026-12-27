//! The `generic` camera: an address typed by the operator.
//!
//! Verified against Home Assistant 2026.11.3, `components/generic/camera.py`:
//! `stream_source` (lines 193-213) renders `options.stream_source` as a
//! template, then, when the result is an absolute URL with no user and no
//! password and the entry has both a `username` and a `password`, puts them
//! in. go2rtc ignores the entry's login and a template alike. The keys live
//! in `options` (the entry's `data` is empty); the ones the 2026.11 migration
//! (`generic/__init__.py`, `async_migrate_entry`, version 2) moved into
//! `options.advanced` are `rtsp_transport`, `verify_ssl`, `framerate` and
//! `authentication`; an entry not migrated yet has them at the top, and both
//! places are read. A camera with no `stream_source` is a still picture asked
//! for again and again (`still_image_url`, `framerate` pictures a second).

use oxrtc_core::spec::SourceSpec;

use super::url::{has_userinfo, is_template, scheme, with_fragment, with_userinfo};
use super::{Built, entry_credentials};
use crate::files::{ConfigEntry, Shape};

/// A stream source Home Assistant renders from a template, or a still image
/// that is: only Home Assistant can.
const TEMPLATE: &str = "a template Home Assistant renders";

pub(super) fn build(entry: &ConfigEntry) -> Built {
    let credentials = entry_credentials(entry);
    if let Some(source) = entry.text("stream_source") {
        if is_template(source) {
            return Built::NeedsLive(format!("stream_source is {TEMPLATE}"));
        }
        let mut url = source.trim().to_owned();
        if let Some((user, password)) = credentials
            && !has_userinfo(&url)
        {
            url = with_userinfo(&url, Some(user), Some(password));
        }
        let scheme = scheme(&url).unwrap_or_default();
        if matches!(scheme.as_str(), "rtsp" | "rtsps") {
            match entry.advanced_text("rtsp_transport") {
                Some("tcp") => url = with_fragment(&url, "transport", "tcp"),
                Some("udp") => url = with_fragment(&url, "transport", "udp"),
                Some("udp_multicast") => url = with_fragment(&url, "transport", "multicast"),
                Some("http") => {
                    return Built::Unsupported(
                        "rtsp_transport http (RTSP tunnelled in HTTP) has no source spelling here".to_owned(),
                    );
                }
                _ => {}
            }
        }
        return finish(entry, url, &scheme, Shape::Stream);
    }
    let Some(still) = entry.text("still_image_url") else {
        return Built::Unsupported("the entry has no stream_source and no still_image_url".to_owned());
    };
    if is_template(still) {
        return Built::NeedsLive(format!("still_image_url is {TEMPLATE}"));
    }
    let mut url = still.trim().to_owned();
    if let Some((user, password)) = credentials
        && !has_userinfo(&url)
    {
        url = with_userinfo(&url, Some(user), Some(password));
    }
    let scheme = scheme(&url).unwrap_or_default();
    if !matches!(scheme.as_str(), "http" | "https") {
        return Built::Unsupported("still_image_url is not an http or https address".to_owned());
    }
    // Home Assistant asks for `framerate` pictures a second (2 by default).
    let framerate = entry.number("framerate").filter(|rate| rate.is_finite() && *rate > 0.0).unwrap_or(2.0);
    let interval = (1000.0 / framerate).round().clamp(10.0, 60_000.0);
    url = with_fragment(&url, "interval", &format!("{interval:.0}"));
    finish(entry, url, &scheme, Shape::Snapshot)
}

/// `verify_ssl` false is `#insecure` where the address is TLS, then the
/// source is parsed. The text of a refused address is never put in the reason.
fn finish(entry: &ConfigEntry, mut url: String, scheme: &str, shape: Shape) -> Built {
    if entry.advanced_flag("verify_ssl") == Some(false) && matches!(scheme, "https" | "rtsps") {
        url = with_fragment(&url, "insecure", "");
    }
    match SourceSpec::parse(&url) {
        Ok(spec) => Built::Static { spec, shape },
        Err(error) => Built::Unsupported(format!("the address of the entry is not a usable source ({error})")),
    }
}
