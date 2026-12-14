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
