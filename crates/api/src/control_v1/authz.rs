//! The one seam every v1 route (and, once they land, `/metrics` and the
//! profiler) asks permission through (F21C1 WHAT (1)).
//!
//! Today it consults the `api.allow_*` keys read from the file
//! ([`crate::config::Permissions`]); authentication itself already ran, in
//! the router's own middleware ([`crate::auth::require`]), loopback
//! included. F20 (authentication v2: users, permissions per action and per
//! path, by address) replaces [`allow`]'s body without any route changing:
//! this enum and this one call per route are the whole contract with it
//! (R7 of `docs/ROADMAP.md`, per-stream permissions).

use std::net::IpAddr;
use std::time::Instant;

use axum::http::StatusCode;

use crate::ApiState;

/// What a route asks permission for. `Read` never names a stream: a list or
/// a single item is always allowed once authenticated, as `GET /api/streams`
/// is today. The others match one `api.allow_*` key.
// `ConfigRead`, `ConfigWrite`, `Metrics` and `Profile` are asked by routes of
// the steps that follow (F21G1, F21O3, F21D2): the seam names them now so that
// F20 maps its actions once.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// A list or a single item.
    Read,
    /// Ending a session, or a stream's running sources (`restart`, `kick`):
    /// `api.allow_kick`, no more power than `DELETE /api/streams`, which is
    /// on by default too.
    Kick,
    /// Setting, replacing or removing a stream through the configuration
    /// routes (`/api/v1/config/streams`, F21G3): `api.allow_stream_changes`,
    /// the key `PUT /api/streams` answers to.
    StreamChange,
    /// Reading the configuration (`api.allow_config_read` or `_write`, either
    /// one: `GET /api/config` already answers on `_write` alone, since an
    /// editor needs to read before it writes).
    ConfigRead,
    /// Writing the configuration: `api.allow_config_write`.
    ConfigWrite,
    /// `GET /metrics` (F21O3): not yet routed, so always allowed for now;
    /// its own key (`metrics.allow_unauthenticated` is a different question,
    /// the listener's own) gates it once that step lands.
    Metrics,
    /// The profiler (F21D1-D4): not yet routed, same note as `Metrics`.
    Profile,
}

/// Whether `action` is allowed under today's configuration; `Err` is the
/// `403` to answer, MediaMTX's error shape, naming the key that would allow
/// it (as [`crate::streams::forbidden`] does for the go2rtc-compatible
/// routes).
pub(crate) fn allow(state: &ApiState, action: Action) -> Result<(), super::V1Error> {
    let permissions = state.settings().permissions;
    let (allowed, key) = match action {
        Action::Read | Action::Metrics | Action::Profile => (true, ""),
        Action::Kick => (permissions.allow_kick, "allow_kick"),
        Action::StreamChange => (permissions.stream_changes, "allow_stream_changes"),
        Action::ConfigRead => (permissions.reads_config(), "allow_config_read"),
        Action::ConfigWrite => (permissions.config_write, "allow_config_write"),
    };
    if allowed {
        Ok(())
    } else {
        Err(super::fail(
            StatusCode::FORBIDDEN,
            format!("disabled by configuration: set api.{key}: true in the file to allow it"),
        ))
    }
}

/// The rate of the routes that end something, per address
/// ([`super::rate::PER_SECOND`] a second, an IPv6 /64 as one): `429` past it.
/// Asked after [`allow`] has said yes to [`Action::Kick`], by every route that
/// does it; `peer` is the address the request is counted under (a trusted
/// proxy's client, not the proxy).
pub(crate) fn pace(state: &ApiState, peer: Option<IpAddr>) -> Result<(), super::V1Error> {
    let group = crate::session::address_group(peer);
    if state.kicks.allow(group, Instant::now()) {
        return Ok(());
    }
    Err(super::fail(
        StatusCode::TOO_MANY_REQUESTS,
        format!("too many requests: at most {} a second from one address", super::rate::PER_SECOND),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use oxrtc_core::Hub;

    use super::*;
    use crate::config::Permissions;

    fn state_with(permissions: Permissions) -> ApiState {
        let hub = Hub::new(oxrtc_core::Drivers::new(), oxrtc_core::Limits::default());
        ApiState::new(hub, "test", crate::Auth::Unauthenticated).with_permissions(permissions)
    }

    #[test]
    fn read_metrics_and_profile_are_always_allowed() {
        let state = state_with(Permissions { allow_kick: false, config_write: false, ..Permissions::default() });
        assert!(allow(&state, Action::Read).is_ok());
        assert!(allow(&state, Action::Metrics).is_ok());
        assert!(allow(&state, Action::Profile).is_ok());
    }

    #[test]
    fn the_31st_kick_in_a_second_from_one_address_is_a_429() {
        let state = state_with(Permissions::default());
        let peer = Some("10.1.2.3".parse().unwrap());
        for _ in 0..crate::control_v1::rate::PER_SECOND {
            assert!(pace(&state, peer).is_ok());
        }
        let Err(response) = pace(&state, peer) else { panic!("the rate must refuse") };
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(pace(&state, Some("10.1.2.4".parse().unwrap())).is_ok(), "another address is counted apart");
    }

    #[test]
    fn kick_and_config_follow_their_own_key() {
        let on = state_with(Permissions { allow_kick: true, config_read: true, ..Permissions::default() });
        assert!(allow(&on, Action::Kick).is_ok());
        assert!(allow(&on, Action::ConfigRead).is_ok());
        let off = state_with(Permissions { allow_kick: false, ..Permissions::default() });
        let Err(response) = allow(&off, Action::Kick) else { panic!("kick must be refused") };
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(allow(&off, Action::ConfigWrite).is_err());
    }
}
