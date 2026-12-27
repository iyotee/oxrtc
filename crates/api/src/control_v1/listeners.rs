//! `GET /api/v1/listeners` (F21C1 WHAT (6), partial): the egress pools the
//! API crate itself bounds (`websocket`, `mp4`/`mjpeg`, `hls`), each with its
//! limit, per-address limit and current use. MediaMTX lists every protocol's
//! listener (address, TLS, connections, refused) because it owns every
//! server; here the RTSP, RTMP, SRT and WebRTC (UDP) listeners are the
//! binary's (`apps/oxrtc`), bound through the core's `ListenerSource`
//! contract once F21O1 lands - not yet, so they are not in this list. Left
//! for a later step (F21O1 merged, the binary wired): `docs/ROADMAP.md` F21C1.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use super::authz::{self, Action};
use crate::ApiState;

#[derive(Debug, Serialize)]
struct ListenerItem {
    kind: &'static str,
    connections: usize,
    limit: usize,
    per_address_limit: usize,
}

/// `GET /api/v1/listeners`.
pub(crate) async fn list(State(state): State<ApiState>) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Read)?;
    let items = vec![
        ListenerItem {
            kind: "websocket",
            connections: state.sockets.used(),
            limit: state.sockets.max(),
            per_address_limit: state.ws_limits.max_sockets_per_ip,
        },
        ListenerItem {
            kind: "mp4",
            connections: state.mp4.used(),
            limit: state.mp4.max(),
            per_address_limit: state.mp4_limits.max_responses_per_ip,
        },
        ListenerItem {
            kind: "hls",
            connections: state.hls.len(),
            limit: state.hls.limits.max_sessions,
            per_address_limit: state.hls.limits.max_sessions_per_ip,
        },
    ];
    Ok(super::ok(&items))
}

#[cfg(test)]
mod tests {
    use oxrtc_core::Hub;

    use super::*;

    #[tokio::test]
    async fn lists_the_three_pools_this_crate_bounds() {
        let hub = Hub::new(oxrtc_core::Drivers::new(), oxrtc_core::Limits::default());
        let state = ApiState::new(hub, "test", crate::Auth::Unauthenticated);
        let response = list(State(state)).await.unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let items: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["websocket", "mp4", "hls"]);
        assert!(items.iter().all(|i| i["limit"].as_u64().unwrap() > 0));
    }
}
