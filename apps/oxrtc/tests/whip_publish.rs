//! A WHIP publisher against the binary itself: the offer is answered, a WHEP
//! viewer gets the pictures, and `DELETE` gives the stream back.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "../../../crates/webrtc/tests/common/publisher.rs"]
#[allow(dead_code, clippy::all, clippy::pedantic)]
mod publisher;
mod whip_kit;

use std::time::Duration;

use common::launch::{API_PASS, API_USER};
use common::whep::play_as;
use whip_kit::{STREAM, Server, keep_sending};

#[tokio::test]
async fn a_whip_publisher_on_the_binary_is_watched_over_whep_and_gives_the_stream_back() {
    let server = Server::start().await;
    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}: {}", reply.status, reply.text()));
    let feed = keep_sending(camera.peer.clone());

    let auth = (API_USER, API_PASS);
    let played = play_as(server.api, auth, STREAM, None, false, 10, Duration::from_secs(10)).await;
    assert_eq!(played.status, 201);
    assert!(played.video_frames >= 10, "the viewer got {} pictures", played.video_frames);

    let gone = server.send("DELETE", &camera.location, None).await;
    assert_eq!(gone.status, 200, "{}", gone.text());
    let again = server.send("DELETE", &camera.location, None).await;
    assert_eq!(again.status, 404, "{}", again.text());
    feed.abort();
    server.stop().await;
}
