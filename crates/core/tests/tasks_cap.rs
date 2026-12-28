//! The census is bounded (F21D4): 5,000 tasks do not make it hold more than
//! its cap, and none is lost from the count. Its own binary: the registry is
//! the process's.

use std::sync::Mutex;

use oxrtc_core::tasks::{CENSUS_CAP, census, register};

/// The two tests read the same registry: one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

#[test]
fn five_thousand_tasks_do_not_exceed_the_cap_and_all_are_counted() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let guards: Vec<_> = (0..5000).map(|i| register("flood", &format!("task/{i}"))).collect();
    let now = census(usize::MAX);
    assert_eq!(now.total, 5000);
    assert_eq!(now.by_kind, vec![("flood", 5000)]);
    assert_eq!(now.oldest.len(), CENSUS_CAP);
    assert_eq!(now.unlisted, 5000 - CENSUS_CAP as u64);
    // The ones listed are the oldest.
    assert_eq!(now.oldest[0].label, "task/0");
    drop(guards);
    let after = census(usize::MAX);
    assert_eq!(after.total, 0);
    assert!(after.oldest.is_empty());
    assert_eq!(after.unlisted, 0);
}

#[test]
fn the_count_returns_to_its_baseline_after_a_wave_of_sessions() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let baseline = census(0).total;
    for _ in 0..3 {
        let wave: Vec<_> = (0..300).map(|i| register("wave", &format!("session/{i}"))).collect();
        assert_eq!(census(0).total, baseline + 300);
        drop(wave);
        assert_eq!(census(0).total, baseline);
    }
}
