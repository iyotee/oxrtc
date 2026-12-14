use super::*;

#[test]
fn a_family_keeps_its_first_type_and_help() {
    let mut b = Builder::new(100);
    b.counter("oxrtc_x_total", "first help", &[("a", "1")], 1);
    b.counter("oxrtc_x_total", "other help", &[("a", "2")], 2);
    b.gauge("oxrtc_x_total", "as a gauge", &[("a", "3")], 3);
    let page = b.finish();
    assert_eq!(page.families.len(), 1);
    let family = &page.families[0];
    assert_eq!(family.help, "first help");
    assert_eq!(family.series.len(), 2);
    assert_eq!(page.losses.rejected, 1, "the gauge of a counter's name");
}

#[test]
fn bad_names_and_repeated_label_sets_are_rejected_and_counted() {
    let mut b = Builder::new(100);
    b.gauge("9bad", "h", &[], 1);
    b.gauge("good", "h", &[("bad-label", "x")], 1);
    b.gauge("good", "h", &[("__name__", "x")], 1);
    b.gauge("good", "h", &[("a", "1"), ("a", "2")], 1);
    b.gauge("good", "h", &[("a", "1"), ("b", "2")], 1);
    b.gauge("good", "h", &[("b", "2"), ("a", "1")], 1);
    b.gauge("good", "h", &[], 1);
    b.gauge("good", "h", &[], 2);
    assert_eq!(b.len(), 2, "one labelled series and the bare one");
    assert_eq!(b.losses().rejected, 6);
    let nine: Vec<(&str, &str)> =
        (0..=MAX_LABELS).map(|i| (["a", "b", "c", "d", "e", "f", "g", "h", "i"][i], "v")).collect();
    b.gauge("wide", "h", &nine, 1);
    assert_eq!(b.losses().rejected, 7, "nine labels");
}

#[test]
fn the_cap_drops_the_series_that_come_last_and_counts_them() {
    let mut b = Builder::new(3);
    for i in 0..10 {
        b.gauge("g", "h", &[("i", &i.to_string())], i);
    }
    assert_eq!(b.len(), 3);
    assert_eq!(b.losses().dropped, 7);
    b.account_for_losses();
    let page = b.finish();
    let names: Vec<&str> = page.families.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["g", "oxrtc_metrics_series_dropped", "oxrtc_metrics_series_rejected"]);
    assert_eq!(page.families[1].series[0].value, Value::Int(7));
    let kept: Vec<_> = page.families[0].series.iter().map(|s| s.labels[0].1.as_str()).collect();
    assert_eq!(kept, ["0", "1", "2"], "stable order: first come, first kept");
}

#[test]
fn the_cap_has_a_floor_and_a_ceiling() {
    let mut b = Builder::new(0);
    b.gauge("g", "h", &[("a", "1")], 1);
    b.gauge("g", "h", &[("a", "2")], 1);
    assert_eq!(b.len(), 1);
    assert_eq!(Builder::new(usize::MAX).max_series, HARD_MAX_SERIES);
}

#[test]
fn values_are_cut_and_cleaned_before_they_are_kept() {
    let mut b = Builder::new(10);
    let long = "x".repeat(1000);
    b.gauge("g", "h", &[("a", &long), ("b", "li\u{0}ne\nbreak")], 1);
    let page = b.finish();
    let labels = &page.families[0].series[0].labels;
    assert_eq!(labels[0].1.len(), MAX_LABEL_VALUE);
    assert_eq!(labels[1].1, "li\u{fffd}ne\nbreak");
}

#[test]
fn a_negative_or_infinite_counter_and_a_reserved_le_are_refused() {
    let mut b = Builder::new(10);
    b.counter_f("c_total", "h", &[], -1.0);
    b.counter_f("c_total", "h", &[], f64::NAN);
    b.counter_f("c_total", "h", &[], f64::INFINITY);
    let h = Histogram::new(&[1.0]).expect("bounds");
    b.histogram("h_seconds", "h", &[("le", "1")], &h);
    b.add("h2", "h", Kind::Histogram, &[], Value::Int(1), None);
    assert_eq!(b.len(), 0);
    assert_eq!(b.losses().rejected, 5);
}

#[test]
fn compat_families_are_marked_untyped_for_openmetrics() {
    let mut b = Builder::new(10);
    b.compat(true);
    b.counter("paths_inbound_bytes", "h", &[], 1);
    b.compat(false);
    b.counter("own_total", "h", &[], 1);
    let page = b.finish();
    assert!(page.families[0].untyped_in_openmetrics);
    assert!(!page.families[1].untyped_in_openmetrics);
}

#[test]
fn a_section_is_attached_to_the_next_new_family_only() {
    let mut b = Builder::new(10);
    b.section(&["Paths"]);
    b.gauge("a", "h", &[("x", "1")], 1);
    b.gauge("a", "h", &[("x", "2")], 1);
    b.gauge("b", "h", &[], 1);
    let page = b.finish();
    assert_eq!(page.families[0].section, ["Paths"]);
    assert!(page.families[1].section.is_empty());
}
