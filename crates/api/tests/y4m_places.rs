//! The places of `GET /api/stream.y4m` (F16 FFRAW3): one FFmpeg per reader, so
//! they are bounded in all and per address, but high enough for an analyser
//! reading every camera from one host, as go2rtc (one process a raw source,
//! any number of readers) lets it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use common::{Api, PASS, Script, USER, basic};
use futures_util::future::BoxFuture;
use oxrtc_api::{RawChunks, RawVideo, RawVideoError};
use oxrtc_core::raw_video::{MAX_READERS, MAX_READERS_PER_IP, RawOptions};
use oxrtc_core::{Codec, ConsumerTag, Stream};
use tower::ServiceExt;

/// A file that starts and then stays open.
struct Endless;

struct Open(bool);

impl RawChunks for Open {
    fn next(&mut self) -> BoxFuture<'_, Option<Bytes>> {
        let first = std::mem::replace(&mut self.0, false);
        Box::pin(async move {
            if !first {
                std::future::pending::<()>().await;
            }
            Some(Bytes::from_static(b"YUV4MPEG2 W2 H2 F15:1 Cmono\n"))
        })
    }
}

impl RawVideo for Endless {
    fn y4m(
        &self,
        _stream: Arc<Stream>,
        _options: RawOptions,
        _tag: ConsumerTag,
    ) -> BoxFuture<'static, Result<Box<dyn RawChunks>, RawVideoError>> {
        Box::pin(async { Ok(Box::new(Open(true)) as Box<dyn RawChunks>) })
    }
}

async fn ask(api: &Api, peer: &str) -> Response {
    let mut request = Request::builder()
        .uri("/api/stream.y4m?src=cam")
        .header(header::AUTHORIZATION, basic(USER, PASS))
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    api.router.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn an_address_has_sixteen_places_and_all_of_them_sixty_four() {
    assert_eq!((MAX_READERS, MAX_READERS_PER_IP), (64, 16));
    let api = Api::build(|state| state.with_raw_video(Arc::new(Endless)));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    let mut held = Vec::new();
    for host in 1..=4 {
        for _ in 0..MAX_READERS_PER_IP {
            let reply = ask(&api, &format!("10.0.0.{host}:1000")).await;
            assert_eq!(reply.status(), StatusCode::OK);
            held.push(reply);
        }
        let over = ask(&api, &format!("10.0.0.{host}:1000")).await;
        assert_eq!(over.status(), StatusCode::SERVICE_UNAVAILABLE, "host {host}");
    }
    assert_eq!(held.len(), MAX_READERS);
    assert_eq!(ask(&api, "10.0.0.9:1000").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    // One goes: its place is free.
    drop(held.pop());
    assert_eq!(ask(&api, "10.0.0.9:1000").await.status(), StatusCode::OK);
}
