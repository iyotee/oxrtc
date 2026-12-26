use crate::rfc3339::format;

#[test]
fn the_epoch_and_known_instants_are_written_in_full() {
    assert_eq!(format(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(format(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    // 2026-12-14T08:30:00.123Z
    assert_eq!(format(1_797_237_000_123), "2026-12-14T08:30:00.123Z");
}

#[test]
fn leap_days_exist_in_2024_and_2000_and_not_in_2100() {
    assert_eq!(format(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
    assert_eq!(format(951_782_400_000), "2000-02-29T00:00:00.000Z");
    // 2100-02-28 23:59:59.999 then 2100-03-01
    assert_eq!(format(4_107_542_399_999), "2100-02-28T23:59:59.999Z");
    assert_eq!(format(4_107_542_400_000), "2100-03-01T00:00:00.000Z");
}

#[test]
fn a_time_beyond_year_9999_is_clamped_not_garbled() {
    assert_eq!(format(u64::MAX), "9999-12-31T23:59:59.999Z");
}

#[test]
fn every_instant_has_the_same_length_and_orders_like_its_number() {
    let mut previous = String::new();
    let mut ms = 0u64;
    while ms < 5_000_000_000_000 {
        let text = format(ms);
        assert_eq!(text.len(), 24, "{text}");
        assert!(text > previous, "{text} after {previous}");
        previous = text;
        ms += 7_654_321_123;
    }
}
