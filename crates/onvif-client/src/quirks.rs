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

/// The longest `Timeout` taken at its word: a camera that writes a century
/// means "does not expire", and a `Duration` of that size only gets added to
/// an `Instant`.
const MAX_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);

/// How long an answer lasts, from the `xs:duration` the camera wrote
/// (`PT60S`, `PT1H30M`, `P1D`, `PT0.5S`). `None` for `PT0S`, for an empty
/// one and for text that is not a duration: the answer is then taken to last,
/// which is what every camera that writes `PT0S` means.
#[must_use]
pub fn lifetime(text: &str) -> Option<Duration> {
    let rest = text.trim().strip_prefix('P')?;
    let (date, time) = rest.split_once('T').map_or((rest, ""), |(d, t)| (d, t));
    let mut seconds = 0.0_f64;
    seconds += sum(date, &[('D', 86_400.0), ('W', 604_800.0)])?;
    seconds += sum(time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)])?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Some(Duration::try_from_secs_f64(seconds).unwrap_or(MAX_LIFETIME).min(MAX_LIFETIME))
}

/// The sum of the `<number><unit>` terms of `part`, each unit once, in `units`' order.
fn sum(part: &str, units: &[(char, f64)]) -> Option<f64> {
    let mut total = 0.0;
    let mut number = String::new();
    for c in part.chars() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            continue;
        }
        let factor = units.iter().find(|(u, _)| *u == c)?.1;
        total += number.parse::<f64>().ok()? * factor;
        number.clear();
    }
    number.is_empty().then_some(total)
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
