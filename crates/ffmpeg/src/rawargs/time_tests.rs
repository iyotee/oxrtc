//! Times, numbers and expressions are read strictly.

use super::{expr, time};

#[test]
fn times_are_seconds_or_clock_forms() {
    for ok in ["0", "90", "1.5", "00:00:20", "1:30", "00:01:30.250", "99:00:00", "5:00"] {
        assert!(time::time(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "-1",
        "1e3",
        "1:2:3:4",
        "00:60:00",
        "00:00:60",
        "1.",
        ".5",
        "100:00:00",
        "a",
        "1 ",
        "00:00:20.5.5",
        "1.5:30",
    ] {
        assert!(time::time(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn numbers_have_no_exponent_and_no_stray_sign() {
    assert_eq!(time::int("42", 0, 100), Ok(42));
    assert_eq!(time::int("-1", -1, 1000), Ok(-1));
    assert!(time::int("-1", 0, 100).is_err());
    assert!(time::int("101", 0, 100).is_err());
    assert!(time::int("+1", 0, 100).is_err());
    assert!(time::int("1e2", 0, 1000).is_err());
    assert!(time::int("0x10", 0, 1000).is_err());
    assert!(time::float("0.5", 0.0, 1.0).is_ok());
    assert!(time::float("5", 0.0, 10.0).is_ok());
    assert!(time::float("1e1", 0.0, 10.0).is_err());
    assert!(time::float(".5", 0.0, 1.0).is_err());
    assert!(time::float("nan", 0.0, 1.0).is_err());
    assert!(time::float("inf", 0.0, f64::MAX).is_err());
}

#[test]
fn rates_sizes_and_bitrates() {
    for ok in ["25", "29.97", "30000/1001", "0.5"] {
        assert!(time::rate(ok).is_ok(), "{ok}");
    }
    for bad in ["0", "30/0", "5000", "1/", "/2", "-5"] {
        assert!(time::rate(bad).is_err(), "{bad}");
    }
    assert!(time::size("1920x1080").is_ok());
    assert!(time::size("16x16384").is_ok());
    assert!(time::size("1920X1080").is_err());
    assert!(time::size("20000x10").is_err());
    for ok in ["128000", "2000k", "2000K", "1M"] {
        assert!(time::bitrate(ok).is_ok(), "{ok}");
    }
    for bad in ["0", "2G", "2000000M", "k", "-1k"] {
        assert!(time::bitrate(bad).is_err(), "{bad}");
    }
}

#[test]
fn expressions_are_numbers_names_operators_and_one_argument_calls() {
    for ok in [
        "iw",
        "iw/2",
        "-2",
        "ih*0.8",
        "trunc(iw/2)*2",
        "(iw-ow)/2",
        "PTS-STARTPTS",
        "N/(FRAME_RATE*TB)",
        "0.5*PTS",
        "--1",
    ] {
        assert!(expr::check(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "/2",
        "iw/",
        "2**2",
        "system(1)",
        "min(1,2)",
        "iw,2",
        "(iw",
        "iw)",
        "1.2.3",
        "\\x",
        "'a'",
        "a b",
        "---1",
        "a=b",
        ".",
        &"1+".repeat(40),
    ] {
        assert!(expr::check(bad).is_err(), "{bad:?}");
    }
    let deep = format!("{}1{}", "(".repeat(8), ")".repeat(8));
    assert!(expr::check(&deep).is_err());
}
