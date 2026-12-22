//! The slate contract as the application sees it: a hub takes one maker, once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{FakeFactory, hub_with, limits};
use oxrtc_core::{Codec, NoGapMaker};

#[tokio::test(start_paused = true)]
async fn a_hub_has_no_maker_until_the_application_sets_one_and_only_once() {
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    assert!(hub.gap_maker().is_none());
    assert!(hub.set_gap_maker(Arc::new(NoGapMaker)));
    assert!(!hub.set_gap_maker(Arc::new(NoGapMaker)), "set once");
    let maker = hub.gap_maker().expect("a maker");
    assert!(!maker.supports(Codec::H264));
}

#[tokio::test(start_paused = true)]
async fn a_resolver_gives_a_stream_made_later_its_slate_and_a_name_set_wins() {
    use oxrtc_core::{GapConfig, GapResolver};
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    let wide = Arc::new(GapConfig { width: 640, height: 360, ..GapConfig::default() });
    let from = wide.clone();
    let resolver: GapResolver = Arc::new(move |name| (name != "plain").then(|| from.clone()));
    assert!(hub.gap_config("garden").is_none(), "no resolver, no slate");
    hub.set_gap_resolver(Some(resolver));
    assert_eq!(hub.gap_config("garden").as_deref(), Some(&*wide), "a name nobody listed is asked");
    assert!(hub.gap_config("plain").is_none(), "the resolver can say no");

    let own = GapConfig { width: 320, height: 180, ..GapConfig::default() };
    hub.set_gap("garden", Some(own.clone())).unwrap();
    assert_eq!(hub.gap_config("garden").as_deref(), Some(&own), "a set name wins");
    hub.set_gap("garden", None).unwrap();
    assert_eq!(hub.gap_config("garden").as_deref(), Some(&*wide), "taken away, the resolver speaks again");

    hub.set_gap_resolver(Some(Arc::new(|_| Some(Arc::new(GapConfig { width: 8, ..GapConfig::default() })))));
    assert!(hub.gap_config("garden").is_none(), "an answer that breaks a bound is no slate");
    hub.set_gap_resolver(None);
    assert!(hub.gap_config("garden").is_none());
}
