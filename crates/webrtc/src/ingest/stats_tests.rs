#![allow(clippy::unwrap_used)]

use std::sync::atomic::Ordering;

use super::*;

fn publication() -> Publication {
    Publication::new(7, Some("192.0.2.9:50000".parse().unwrap()), Some("Edge/158"), "cam")
}

#[test]
fn a_new_publication_is_connecting_and_empty() {
    let stats = publication().snapshot();
    assert_eq!((stats.id, stats.stream.as_str(), stats.state), (7, "cam", PublisherState::Connecting));
    assert_eq!(stats.user_agent.as_deref(), Some("Edge/158"));
    assert_eq!((stats.bytes, stats.packets, stats.lost, stats.width, stats.fps), (0, 0, 0, 0, 0));
    assert!(stats.codecs.is_empty() && stats.tracks.is_empty());
}

#[test]
fn the_state_follows_the_connection_then_the_announcement() {
    let publication = publication();
    publication.connected();
    assert_eq!(publication.snapshot().state, PublisherState::Connected);
    publication.refresh(Refresh {
        keyframes: 3,
        dropped: 2,
        announced: true,
        size: (1280, 720),
        fps: 25,
        reports: (4, 1),
        codecs: vec![Codec::H264, Codec::Opus],
        tracks: Vec::new(),
    });
    let stats = publication.snapshot();
    assert_eq!(stats.state, PublisherState::Publishing);
    assert_eq!(stats.state.as_str(), "publishing");
    assert_eq!((stats.width, stats.height, stats.fps, stats.keyframes, stats.dropped), (1280, 720, 25, 3, 2));
    assert_eq!(stats.codecs, vec![Codec::H264, Codec::Opus]);
    assert_eq!((stats.reports_taken, stats.reports_refused), (4, 1));
}

#[test]
fn the_counters_of_the_shared_reception_are_the_listing() {
    let publication = publication();
    publication.shared.bytes.store(1000, Ordering::Relaxed);
    publication.shared.packets.store(10, Ordering::Relaxed);
    publication.shared.lost.store(1, Ordering::Relaxed);
    publication.shared.nack_sent.store(4, Ordering::Relaxed);
    publication.shared.pli_sent.store(2, Ordering::Relaxed);
    publication.shared.fir_sent.store(1, Ordering::Relaxed);
    let stats = publication.snapshot();
    assert_eq!((stats.bytes, stats.packets, stats.lost, stats.nack, stats.pli), (1000, 10, 1, 4, 3));
}

#[test]
fn a_long_user_agent_is_cut() {
    let long = "x".repeat(1000);
    let publication = Publication::new(1, None, Some(&long), "cam");
    assert_eq!(publication.snapshot().user_agent.unwrap().len(), 256);
}
