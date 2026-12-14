use super::*;

fn value(key: &str, raw: &str) -> Result<String, String> {
    canonical(find(key).unwrap(), raw)
}

#[test]
fn the_tables_do_not_overlap_and_have_no_repeats() {
    for (at, (name, _)) in KEYS.iter().enumerate() {
        assert!(refused(name).is_none(), "{name} is both offered and refused");
        assert!(!KEYS.iter().skip(at + 1).any(|(other, _)| other == name), "{name} twice");
    }
    for (name, why) in REFUSED {
        assert!(find(name).is_none() && !why.is_empty(), "{name}");
    }
}

#[test]
fn numbers_are_whole_and_in_range() {
    assert_eq!(value("fontsize", "12").as_deref(), Ok("12"));
    assert_eq!(value("fontsize", "6").as_deref(), Ok("6"));
    assert_eq!(value("fontsize", "512").as_deref(), Ok("512"));
    assert_eq!(value("shadowx", "-3").as_deref(), Ok("-3"));
    for bad in ["5", "513", "", "1.5", "0x10", "1e2", " 12", "12 ", "+12", "99999999", "h/10", "-"] {
        assert!(value("fontsize", bad).is_err(), "{bad:?}");
    }
}

#[test]
fn expressions_use_their_own_names() {
    assert_eq!(value("x", "(w - tw)/2").as_deref(), Ok("(w-tw)/2"));
    assert_eq!(value("y", "h-th-10").as_deref(), Ok("h-th-10"));
    assert_eq!(value("alpha", "if(lt(t,2),t/2,1)").as_deref(), Ok("if(lt(t,2),t/2,1)"));
    assert!(value("alpha", "w").is_err());
    assert!(value("x", "st(0,1)").is_err());
}

#[test]
fn borders_are_one_to_four_widths() {
    assert_eq!(value("boxborderw", "5").as_deref(), Ok("5"));
    assert_eq!(value("boxborderw", "5|10").as_deref(), Ok("5|10"));
    assert_eq!(value("boxborderw", "1|2|3|4").as_deref(), Ok("1|2|3|4"));
    for bad in ["1|2|3|4|5", "-1", "513", "5+2", "", "|", "1||2", "w"] {
        assert!(value("boxborderw", bad).is_err(), "{bad:?}");
    }
}

#[test]
fn booleans_alignment_and_words() {
    assert_eq!(value("box", "true").as_deref(), Ok("1"));
    assert_eq!(value("box", "0").as_deref(), Ok("0"));
    assert!(value("box", "yes").is_err());
    assert_eq!(value("text_align", "center|middle").as_deref(), Ok("center+middle"));
    assert_eq!(value("text_align", "L+T").as_deref(), Ok("L+T"));
    assert!(value("text_align", "centre").is_err());
    assert!(value("text_align", "").is_err());
    assert_eq!(value("expansion", "none").as_deref(), Ok("none"));
    assert!(value("expansion", "strftime").is_err());
    assert!(value("y_align", "baseline").is_ok());
    assert!(value("y_align", "Baseline").is_err());
}

#[test]
fn colours_go_to_the_colour_reader() {
    assert_eq!(value("fontcolor", "White@0.5").as_deref(), Ok("white@0.5"));
    assert!(value("boxcolor", "nothing").is_err());
}
