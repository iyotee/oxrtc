//! The panic counter counts, remembers where, never what, and lets the
//! previous hook run (F21D4). Its own binary: the hook is the process's.

use std::sync::atomic::{AtomicBool, Ordering};

use oxrtc_core::panics;

static PREVIOUS_RAN: AtomicBool = AtomicBool::new(false);

#[test]
fn a_panic_is_counted_with_its_place_and_not_its_message() {
    std::panic::set_hook(Box::new(|_| PREVIOUS_RAN.store(true, Ordering::SeqCst)));
    panics::install();
    panics::install();
    assert_eq!(panics::count(), 0);
    assert_eq!(panics::last_location(), None);

    let caught = std::panic::catch_unwind(|| {
        panic!("secret-token-abc from a client");
    });
    assert!(caught.is_err());

    assert_eq!(panics::count(), 1, "a second install must not count a panic twice");
    let place = panics::last_location().unwrap_or_default();
    assert!(place.contains("panics.rs"), "{place}");
    assert!(!place.contains("secret-token-abc"));
    assert!(PREVIOUS_RAN.load(Ordering::SeqCst), "the hook that was there runs after the count");

    let thread = std::thread::spawn(|| {
        panic!("another");
    });
    assert!(thread.join().is_err());
    assert_eq!(panics::count(), 2);
}
