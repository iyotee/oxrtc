use super::*;

#[test]
fn the_shapes_cameras_and_clients_write_are_read() {
    for (text, secs) in [
        ("PT5S", 5.0),
        ("PT60S", 60.0),
        ("PT1M", 60.0),
        ("P0DT0H1M0S", 60.0),
        ("PT1H30M", 5400.0),
        ("P1D", 86_400.0),
        ("P1W", 604_800.0),
        ("PT0.5S", 0.5),
        ("PT0S", 0.0),
        (" PT10S ", 10.0),
    ] {
        assert_eq!(parse(text), Some(Duration::from_secs_f64(secs)), "{text}");
    }
}

#[test]
fn what_is_not_a_duration_is_refused_and_a_huge_one_is_capped() {
    for text in ["", "P", "PT", "5", "PT5", "-PT5S", "PTxS", "P5X", "PT1.2.3S"] {
        assert_eq!(parse(text), None, "{text}");
    }
    assert_eq!(parse("P100Y"), Some(MAX));
    assert_eq!(parse(&format!("PT{}S", "9".repeat(40))), Some(MAX));
    assert_eq!(parse(&"P".repeat(1000)), None);
}

#[test]
fn what_is_written_is_read_back() {
    for d in [Duration::ZERO, Duration::from_secs(10), Duration::from_millis(1500), Duration::from_millis(7), MAX] {
        assert_eq!(parse(&format(d)), Some(d));
    }
    assert_eq!(format(Duration::from_secs(5)), "PT5S");
}
