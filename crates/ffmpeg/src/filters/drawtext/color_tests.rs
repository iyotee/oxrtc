use super::*;

#[test]
fn names_hex_and_alpha() {
    assert_eq!(canonical("white").as_deref(), Ok("white"));
    assert_eq!(canonical("White").as_deref(), Ok("white"));
    assert_eq!(canonical("black@0.5").as_deref(), Ok("black@0.5"));
    assert_eq!(canonical("red@1").as_deref(), Ok("red@1"));
    assert_eq!(canonical("red@.25").as_deref(), Ok("red@.25"));
    assert_eq!(canonical("#FF0000").as_deref(), Ok("#ff0000"));
    assert_eq!(canonical("0xFF000080").as_deref(), Ok("#ff000080"));
    assert_eq!(canonical("#00ff00@0.5").as_deref(), Ok("#00ff00@0.5"));
}

#[test]
fn anything_else_is_refused() {
    assert!(matches!(canonical("random"), Err(ColorError::Name(_))));
    assert!(matches!(canonical(""), Err(ColorError::Name(_))));
    assert!(matches!(canonical("whit"), Err(ColorError::Name(_))));
    assert_eq!(canonical("#fff"), Err(ColorError::Hex));
    assert_eq!(canonical("#gg0000"), Err(ColorError::Hex));
    assert_eq!(canonical("#ff00000"), Err(ColorError::Hex));
    assert_eq!(canonical("red@2"), Err(ColorError::Alpha));
    assert_eq!(canonical("red@"), Err(ColorError::Alpha));
    assert_eq!(canonical("red@."), Err(ColorError::Alpha));
    assert_eq!(canonical("red@-1"), Err(ColorError::Alpha));
    assert_eq!(canonical("red@0.12345"), Err(ColorError::Alpha));
    assert_eq!(canonical("red@0x80"), Err(ColorError::Alpha));
    assert_eq!(canonical("red@1@2"), Err(ColorError::Alpha));
    assert!(canonical("red:blue").is_err());
    assert!(canonical("red,blue").is_err());
}

#[test]
fn the_table_has_no_repeats_and_is_lower_case() {
    for (at, name) in NAMES.iter().enumerate() {
        assert_eq!(*name, name.to_ascii_lowercase());
        assert!(!NAMES.get(at + 1..).unwrap().contains(name), "{name} twice");
    }
}
