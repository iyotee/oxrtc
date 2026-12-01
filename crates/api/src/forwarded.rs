//! The client behind a trusted proxy (`api.trusted_proxies`, D62).
//!
//! Every limit that counts a client by its address (the MP4 responses, the
//! WebSockets, the WebRTC and HLS sessions, the failed logins), the consumer
//! listing and the logs read it from the connection's `ConnectInfo`. For a
//! connection from a peer in the list that is replaced, before any route or
//! other layer runs, by the client `X-Forwarded-For` (or `Forwarded`, or
//! `X-Real-IP`) names: the right-most hop that is not itself a trusted proxy.
//! From any other peer the headers are not read at all, so a client cannot
//! pose as another by writing one.
//!
//! The client's port is not known: the address is counted with port 0.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use oxrtc_net::{Forwarding, client_address};

use crate::ApiState;
use crate::counted::PeerAddr;

/// The values of a header that are text, in order.
fn lines<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    headers.get_all(name).iter().filter_map(|value| value.to_str().ok()).collect()
}

/// The client of a request from `peer`, the connection's own address: `peer`
/// itself unless it is a trusted proxy that names another.
pub(crate) fn client_of(state: &ApiState, peer: SocketAddr, headers: &HeaderMap) -> SocketAddr {
    if !state.trusted_proxies.contains(peer.ip()) {
        return peer;
    }
    let forwarded_for = lines(headers, "x-forwarded-for");
    let forwarded = lines(headers, "forwarded");
    let real_ip = headers.get("x-real-ip").and_then(|v| v.to_str().ok());
    let client = client_address(
        peer.ip(),
        &state.trusted_proxies,
        Forwarding { forwarded_for: &forwarded_for, forwarded: &forwarded, real_ip },
    );
    if client == peer.ip() { peer } else { SocketAddr::new(client, 0) }
}

/// The layer: counts the request under its client.
pub(crate) async fn count_client(State(state): State<ApiState>, mut request: Request, next: Next) -> Response {
    if !state.trusted_proxies.is_empty() {
        if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<PeerAddr>>() {
            if let Some(socket) = peer.socket {
                let client = client_of(&state, socket, request.headers());
                if peer.addr != Some(client) {
                    let replaced = peer.counted_as(client);
                    request.extensions_mut().insert(ConnectInfo(replaced));
                }
            }
        } else if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>().copied() {
            let client = client_of(&state, peer, request.headers());
            if client != peer {
                request.extensions_mut().insert(ConnectInfo(client));
            }
        }
    }
    next.run(request).await
}
