//! The registry is process-wide: every value a test registers is its own.

use super::*;

#[test]
fn a_registered_value_is_hidden_wherever_it_stands() {
    assert_eq!(register("zq-hunter-two-9f1"), Registered::Added);
    let text = "dial failed: password zq-hunter-two-9f1 refused (zq-hunter-two-9f1)";
    assert_eq!(scrub_values(text), "dial failed: password *** refused (***)");
}

#[test]
fn nothing_registered_in_the_text_borrows_it() {
    let text = "nothing to hide in this one";
    assert!(matches!(scrub_values(text), Cow::Borrowed(_)));
}

#[test]
fn the_longest_value_wins_where_one_holds_the_other() {
    register("kx-long-base-77");
    register("kx-long-base-77-and-more");
    assert_eq!(scrub_values("a kx-long-base-77-and-more b kx-long-base-77 c"), "a *** b *** c");
}

#[test]
fn a_value_is_found_in_text_that_holds_multibyte_characters() {
    register("wd-sécret-é9");
    assert_eq!(scrub_values("é wd-sécret-é9 ü wd-sécret-é9"), "é *** ü ***");
    // A value that stops inside a character of the text is not found there.
    assert_eq!(scrub_values("wd-sécret"), "wd-sécret");
}

#[test]
fn a_short_value_is_refused_and_so_is_a_repeat() {
    assert_eq!(register("abc"), Registered::TooShort);
    assert_eq!(register(""), Registered::TooShort);
    assert_eq!(register("rp-twice-1234"), Registered::Added);
    assert_eq!(register("rp-twice-1234"), Registered::Known);
    assert_eq!(register(&"x".repeat(MAX_LEN + 1)), Registered::TooLong);
}

#[test]
fn the_set_is_bounded_and_the_refusal_is_said() {
    let mut set = Set::default();
    for n in 0..MAX_VALUES {
        assert_eq!(set.add(&format!("value-{n:04}")), Registered::Added);
    }
    assert_eq!(set.add("one-more-value"), Registered::Full);
    assert_eq!(set.add("value-0001"), Registered::Known, "a known value is known, not a refusal");
    assert_eq!(set.scrub("see value-0511 and value-0000"), "see *** and ***");
}

#[test]
fn overlapping_values_are_hidden_once_from_the_left() {
    let mut set = Set::default();
    set.add("abcdef");
    set.add("defghi");
    assert_eq!(set.scrub("abcdefghi"), "***ghi");
}

#[test]
fn redact_hides_the_values_too() {
    register("rd-token-5551212");
    let hidden = crate::spec::redact("login with rd-token-5551212 failed");
    assert_eq!(hidden, "login with *** failed");
}
