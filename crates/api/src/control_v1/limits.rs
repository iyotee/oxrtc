//! `GET /api/v1/limits` (F21C1 WHAT (6)): every bound this server enforces,
//! with its value and, where the server tracks one, how much of it is used
//! now - the "everything bounded" view neither reference has (MediaMTX and
//! go2rtc each answer part of this through their own routes, none through
//! one list).

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use super::authz::{self, Action};
use crate::ApiState;

#[derive(Debug, Serialize)]
struct LimitItem {
    name: &'static str,
    value: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    used: Option<u64>,
}

fn limit(name: &'static str, value: usize) -> LimitItem {
    LimitItem { name, value: value as u64, used: None }
}

fn limit_used(name: &'static str, value: usize, used: usize) -> LimitItem {
    LimitItem { name, value: value as u64, used: Some(used as u64) }
}

/// `GET /api/v1/limits`.
pub(crate) async fn list(State(state): State<ApiState>) -> Result<Response, super::V1Error> {
    authz::allow(&state, Action::Read)?;
    let core = state.hub.limits();
    let mut items = vec![
        limit_used("streams", core.max_streams, state.hub.len()),
        limit("sources_per_stream", core.max_sources_per_stream),
        limit("tracks_per_source", core.max_tracks_per_source),
        limit("consumers_per_stream", core.max_consumers_per_stream),
        limit("frame_bytes", core.max_frame_bytes),
        limit("request_body_bytes", crate::routes::MAX_BODY_BYTES),
        limit("query_parameters", crate::routes::MAX_QUERY_PAIRS),
        // The listener's own semaphore is not read from here (`listener.rs`
        // keeps it to itself): its two bounds are still worth naming, with
        // no current use.
        limit("connections", crate::listener::MAX_CONNECTIONS),
        limit("connections_per_address", crate::listener::MAX_CONNECTIONS_PER_IP),
        limit_used("websocket_sockets", state.sockets.max(), state.sockets.used()),
        limit("websocket_sockets_per_address", state.ws_limits.max_sockets_per_ip),
        limit_used("mp4_responses", state.mp4.max(), state.mp4.used()),
        limit("mp4_responses_per_address", state.mp4_limits.max_responses_per_ip),
        limit_used("hls_sessions", state.hls.limits.max_sessions, state.hls.len()),
        limit("hls_sessions_per_address", state.hls.limits.max_sessions_per_ip),
        limit_used("preloads", state.preloads.max(), state.preloads.len()),
    ];
    // The server's shared budget of queued output (`GET /api`'s
    // `output_memory`, the same snapshot): the bound that decides how many
    // readers it carries.
    if let Some(memory) = state.hub.output_memory().map(|budget| budget.snapshot()) {
        items.push(LimitItem { name: "output_memory_bytes", value: memory.budget, used: Some(memory.held) });
    }
    Ok(super::ok(&items))
}

#[cfg(test)]
mod tests {
    use oxrtc_core::Hub;
    use oxrtc_core::host_memory::{HostMemory, HostReading};
    use oxrtc_core::memory::{BudgetSize, MemoryBudget};

    use super::*;

    struct Unreadable;
    impl HostMemory for Unreadable {
        fn read(&self) -> Option<HostReading> {
            None
        }
    }

    /// The largest bound of the server was missing from the list.
    #[tokio::test]
    async fn the_output_memory_budget_is_a_limit_with_its_use() {
        let hub = Hub::new(oxrtc_core::Drivers::new(), oxrtc_core::Limits::default());
        let host = Box::new(Unreadable);
        assert!(hub.set_output_memory(MemoryBudget::new(BudgetSize::Bytes(64 << 20), host)));
        let state = ApiState::new(hub, "test", crate::Auth::Unauthenticated);
        let response = list(State(state)).await.unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let items: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        let memory = items.iter().find(|i| i["name"] == "output_memory_bytes").expect("listed");
        assert_eq!((memory["value"].as_u64(), memory["used"].as_u64()), (Some(64 << 20), Some(0)));
    }

    #[tokio::test]
    async fn every_limit_is_named_once_and_streams_has_a_use() {
        let hub = Hub::new(oxrtc_core::Drivers::new(), oxrtc_core::Limits::default());
        let state = ApiState::new(hub, "test", crate::Auth::Unauthenticated);
        let response = list(State(state)).await.unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let items: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(names.len(), sorted.len(), "a name is listed twice: {names:?}");
        let streams = items.iter().find(|i| i["name"] == "streams").unwrap();
        assert_eq!(streams["used"], 0);
    }
}
