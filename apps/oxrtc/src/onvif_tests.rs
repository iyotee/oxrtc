// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Weak;

use oxrtc_http_client::{HttpClientConfig, HttpFactory};
use oxrtc_rtsp_client::{RtspClientConfig, RtspFactory};

use super::*;
use crate::backends::LateFactory;

fn delegate() -> FollowedFactories {
    let late = LateFactory::new(&["rtsp", "rtsps", "rtspx"]);
    assert!(late.set(Arc::new(RtspFactory::new(RtspClientConfig::default()))));
    FollowedFactories::new([late as Arc<dyn SourceFactory>, Arc::new(HttpFactory::new(HttpClientConfig::default()))])
}

fn build(text: &str) -> Result<Arc<dyn SourceDriver>, SpecError> {
    delegate().build(&SourceSpec::parse(text).unwrap(), &FactoryCtx::new(Weak::new(), "cam"))
}

#[test]
fn a_camera_address_is_built_by_the_factory_of_its_scheme() {
    for text in [
        "rtsp://admin:pw@10.0.0.9:554/Streaming/Channels/101#timeout=20",
        "rtsps://admin:pw@10.0.0.9:322/live#insecure",
        "http://admin:pw@10.0.0.9/snapshot.jpg",
        "https://admin:pw@10.0.0.9/snapshot.jpg#insecure",
    ] {
        assert!(build(text).is_ok(), "{text}");
    }
}

#[test]
fn the_camera_timeout_reaches_the_rtsp_source_through_the_fragments_of_the_onvif_one() {
    let driver = build("rtsp://admin:pw@10.0.0.9/live#timeout=30").unwrap();
    assert_eq!(driver.stall_timeout(), Some(std::time::Duration::from_secs(30)));
}

#[test]
fn a_scheme_no_factory_reads_is_refused_without_quoting_the_address() {
    let message = build("ftp://admin:pw@10.0.0.9/x").err().unwrap().to_string();
    assert!(message.contains("ftp"), "{message}");
    assert!(!message.contains("pw"), "{message}");
}
