//! What real cameras do with a stream address, which the specification does
//! not say (`OVB3`).
//!
//! Each rule here has the camera it comes from, and a test that builds that
//! camera's answer. The ones the typed messages and the host policy already
//! carry are named for the record, so that the list is whole:
//!
//! - Dahua writes `rtsp://host/cam/realmonitor?channel=1&subtype=1&unicast=true&proto=Onvif`
//!   and some firmware XML-escapes the ampersands twice: `oxrtc_onvif::value::clean_uri`
//!   folds `&amp;` back, [`crate::uri::finish`] keeps the query as it is;
//! - Reolink (`:8000`), TP-Link and Tapo (`:2020`, `/onvif/device_service`)
//!   and OpenIPC (`PROFILE_000`) differ only in the device address and the
//!   token, which the source text carries as go2rtc's does;
//! - a camera behind NAT or Docker answers its private address, and one that
//!   serves RTSP on another port than the ONVIF one answers that port: the
//!   host policy replaces the first and keeps the second;
//! - a camera whose address is good for one connection (`InvalidAfterConnect`)
//!   or for a while (`Timeout`): [`reusable`] says when a kept answer may
//!   be played again, whatever `#resolve=once` asked for;
//! - a camera that serves `Timeout` as `PT0S`: the address lasts ([`lifetime`]).

use std::net::IpAddr;
use std::time::Duration;

use oxrtc_onvif::media::MediaUri;

use crate::source::Resolved;

/// How long an answer lasts, from the `xs:duration` the camera wrote
/// (`PT60S`, `PT1H30M`, `P1D`, `PT0.5S`), capped at
/// [`oxrtc_onvif::duration::MAX`]. `None` for `PT0S`, for an empty one and for
/// text that is not a duration: the answer is then taken to last, which is
/// what every camera that writes `PT0S` means.
#[must_use]
pub fn lifetime(text: &str) -> Option<Duration> {
    oxrtc_onvif::duration::parse(text).filter(|d| !d.is_zero())
}

/// The answer the session hands the source: the camera's address and what it
/// says about how long it holds.
#[must_use]
pub fn resolved_from(uri: &MediaUri, device_addrs: Vec<IpAddr>, backchannel: bool) -> Resolved {
    Resolved {
        uri: uri.uri.clone(),
        device_addrs,
        invalid_after_connect: uri.invalid_after_connect,
        valid_for: lifetime(&uri.timeout),
        backchannel,
    }
}

/// Whether an answer given `age` ago may be played again without asking the
/// camera: never when it was good for one connection, and not past its `Timeout`.
#[must_use]
pub fn reusable(answer: &Resolved, age: Duration) -> bool {
    !answer.invalid_after_connect && answer.valid_for.is_none_or(|limit| age < limit)
}

#[cfg(test)]
#[path = "quirks_tests.rs"]
mod tests;
