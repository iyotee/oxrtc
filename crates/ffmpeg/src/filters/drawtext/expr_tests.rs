use proptest::prelude::*;

use super::*;

const NAMES: [&str; 6] = ["w", "h", "tw", "text_h", "t", "n"];

fn ok(src: &str) -> String {
    canonical(src, &NAMES).unwrap()
}

fn err(src: &str) -> ExprError {
    canonical(src, &NAMES).unwrap_err()
}

#[test]
fn the_usual_positions_are_accepted_and_written_without_spaces() {
    assert_eq!(ok("2"), "2");
    assert_eq!(ok("(w-tw)/2"), "(w-tw)/2");
    assert_eq!(ok("( w - tw ) / 2"), "(w-tw)/2");
    assert_eq!(ok("h-text_h-10"), "h-text_h-10");
    assert_eq!(ok("-5"), "-5");
    assert_eq!(ok("w*0.5"), "w*0.5");
    assert_eq!(ok("min(10, h)"), "min(10,h)");
    assert_eq!(ok("if(lt(t,5),10,20)"), "if(lt(t,5),10,20)");
    assert_eq!(ok("if(gt(n,3),1)"), "if(gt(n,3),1)");
    assert_eq!(ok("clip(t*10,0,w)"), "clip(t*10,0,w)");
    assert_eq!(ok("w-mod(n*4,w+tw)"), "w-mod(n*4,w+tw)");
}

#[test]
fn what_the_language_does_not_have_is_refused() {
    assert!(matches!(err("w;h"), ExprError::Trailing | ExprError::Character(';')));
    assert_eq!(err("a"), ExprError::Name("a".into()));
    assert_eq!(err("main_w"), ExprError::Name("main_w".into()));
    assert_eq!(err("st(0,1)"), ExprError::Function("st".into()));
    assert_eq!(err("rand(1,2)"), ExprError::Function("rand".into()));
    assert_eq!(err("w%2"), ExprError::Trailing);
    assert_eq!(err("w:h"), ExprError::Trailing);
    assert_eq!(err("'1'"), ExprError::Character('\''));
    assert_eq!(err("w,h"), ExprError::Trailing);
    assert_eq!(err(""), ExprError::Expected);
    assert_eq!(err("(w"), ExprError::Expected);
    assert_eq!(err("w)"), ExprError::Trailing);
    assert_eq!(err("1.2.3"), ExprError::Number("1.2.3".into()));
    assert_eq!(err("."), ExprError::Number(".".into()));
    assert_eq!(err("1/"), ExprError::Expected);
    assert_eq!(err("min(1)"), ExprError::Arity("min", "2".into()));
    assert_eq!(err("if(1,2,3,4)"), ExprError::Arity("if", "2 to 3".into()));
    assert_eq!(err("w\u{e9}"), ExprError::Trailing);
}

#[test]
fn nesting_and_length_are_capped() {
    let deep = format!("{}1{}", "(".repeat(40), ")".repeat(40));
    assert_eq!(err(&deep), ExprError::Depth);
    assert_eq!(err(&"-".repeat(40)), ExprError::Depth);
    assert_eq!(err(&format!("w{}", "+1".repeat(70))), ExprError::TooLong);
    // 119 bytes is still in.
    assert!(canonical(&format!("{}1", "1+".repeat(59)), &NAMES).is_ok());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// An accepted expression is written with only the language's characters,
    /// and is accepted again, unchanged.
    #[test]
    fn what_is_accepted_is_canonical(src in "[ a-z_0-9.+*/(),:;'%^-]{0,50}") {
        if let Ok(written) = canonical(&src, &NAMES) {
            prop_assert!(written.chars().all(|c| c.is_ascii_alphanumeric() || "_.+-*/(),".contains(c)), "{written}");
            prop_assert_eq!(canonical(&written, &NAMES), Ok(written));
        }
    }
}
