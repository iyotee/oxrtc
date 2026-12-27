use tokio::task::AbortHandle;

use super::*;

fn no_timer(_: u64, _: Duration) -> Result<AbortHandle, GapError> {
    Err(GapError::Invalid("no timer expected"))
}

fn text(text: &str) -> Option<GapForce> {
    Some(GapForce { text: Some(text.to_owned()), lasts: None })
}

#[test]
fn the_same_text_again_keeps_its_start_and_a_new_text_is_a_change() {
    let set = ForcedSet::default();
    assert!(set.set("cam", text("A"), 8, no_timer).unwrap());
    let first = set.get("cam").unwrap().since;
    assert!(!set.set("cam", text("A"), 8, no_timer).unwrap(), "nothing a reader sees changed");
    assert_eq!(set.get("cam").unwrap().since, first);
    assert!(set.set("cam", text("B"), 8, no_timer).unwrap());
    assert_eq!(set.get("cam").unwrap().text.as_deref(), Some("B"));
    assert!(set.set("cam", None, 8, no_timer).unwrap());
    assert!(!set.set("cam", None, 8, no_timer).unwrap());
}

#[test]
fn the_streams_with_a_maintenance_slate_are_bounded() {
    let set = ForcedSet::default();
    set.set("a", text("x"), 2, no_timer).unwrap();
    set.set("b", text("x"), 2, no_timer).unwrap();
    assert!(set.set("c", text("x"), 2, no_timer).is_err());
    // A stream that has one is replaced, not refused.
    set.set("a", text("y"), 2, no_timer).unwrap();
    assert!(!set.forget("c") && set.forget("a"));
}

#[test]
fn a_timer_that_cannot_be_started_leaves_the_state_as_it_was() {
    let set = ForcedSet::default();
    set.set("cam", text("A"), 8, no_timer).unwrap();
    let asked = GapForce { text: Some("B".into()), lasts: Some(Duration::from_secs(5)) };
    assert!(set.set("cam", Some(asked), 8, no_timer).is_err());
    assert_eq!(set.get("cam").unwrap().text.as_deref(), Some("A"));
}

#[test]
fn only_the_entry_of_a_generation_is_lifted_by_its_timer() {
    let set = ForcedSet::default();
    set.set("cam", text("A"), 8, no_timer).unwrap();
    assert!(!set.expire("cam", u64::MAX));
    assert!(set.get("cam").is_some());
}
