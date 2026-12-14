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

use axum::http::StatusCode;
use axum::response::Response;

use crate::ApiState;

/// What a route asks permission for. `Read` never names a stream: a list or
/// a single item is always allowed once authenticated, as `GET /api/streams`
/// is today. The others match one `api.allow_*` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// A list or a single item.
    Read,
    /// Ending a session, or a stream's running sources (`restart`, `kick`):
    /// `api.allow_kick`, no more power than `DELETE /api/streams`, which is
    /// on by default too.
    Kick,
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
pub(crate) fn allow(state: &ApiState, action: Action) -> Result<(), Response> {
    let (allowed, key) = match action {
        Action::Read | Action::Metrics | Action::Profile => (true, ""),
        Action::Kick => (state.permissions.allow_kick, "allow_kick"),
        Action::ConfigRead => (state.permissions.reads_config(), "allow_config_read"),
        Action::ConfigWrite => (state.permissions.config_write, "allow_config_write"),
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
    fn kick_and_config_follow_their_own_key() {
        let on = state_with(Permissions { allow_kick: true, config_read: true, ..Permissions::default() });
        assert!(allow(&on, Action::Kick).is_ok());
        assert!(allow(&on, Action::ConfigRead).is_ok());
        let off = state_with(Permissions { allow_kick: false, ..Permissions::default() });
        let Err(response) = allow(&off, Action::Kick) else { panic!("kick must be refused") };
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(matches!(allow(&off, Action::ConfigWrite), Err(_)));
    }
}
