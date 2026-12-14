use super::*;
use crate::builder::Builder;

fn text(page: &Page, f: Format) -> String {
    String::from_utf8(render(page, f)).expect("utf-8")
}

#[test]
fn prometheus_text_has_help_type_and_escaped_labels() {
    let mut b = Builder::new(100);
    b.counter("oxrtc_requests_total", "Requests \\ served\nonce.", &[("path", "a\"b\\c\nd")], 7);
    b.gauge_f("oxrtc_temp", "t", &[], 1.5);
    let out = text(&b.finish(), Format::Prometheus);
    assert_eq!(
        out,
        "# HELP oxrtc_requests_total Requests \\\\ served\\nonce.\n\
         # TYPE oxrtc_requests_total counter\n\
         oxrtc_requests_total{path=\"a\\\"b\\\\c\\nd\"} 7\n\
         # HELP oxrtc_temp t\n# TYPE oxrtc_temp gauge\noxrtc_temp 1.5\n"
    );
}

#[test]
fn openmetrics_names_a_counter_without_total_and_ends_with_eof() {
    let mut b = Builder::new(100);
    b.counter_since("oxrtc_x_total", "x", &[("k", "v")], 3, 1700000000.5);
    b.counter("not_a_counter_name", "n", &[], 1);
    let out = text(&b.finish(), Format::OpenMetrics);
    assert_eq!(
        out,
        "# HELP oxrtc_x x\n# TYPE oxrtc_x counter\n\
         oxrtc_x_total{k=\"v\"} 3\noxrtc_x_created{k=\"v\"} 1700000000.5\n\
         # HELP not_a_counter_name n\n# TYPE not_a_counter_name unknown\nnot_a_counter_name 1\n# EOF\n"
    );
}

#[test]
fn openmetrics_declares_mediamtx_names_unknown_and_drops_section_comments() {
    let mut b = Builder::new(100);
    b.compat(true);
    b.section(&["Paths", "A note."]);
    b.gauge("paths", "p", &[("name", "cam")], 1);
    let page = b.finish();
    assert_eq!(
        text(&page, Format::OpenMetrics),
        "# HELP paths p\n# TYPE paths unknown\npaths{name=\"cam\"} 1\n# EOF\n"
    );
    assert_eq!(
        text(&page, Format::Prometheus),
        "# Paths\n# A note.\n# HELP paths p\n# TYPE paths gauge\npaths{name=\"cam\"} 1\n"
    );
}

#[test]
fn sections_are_separated_by_a_blank_line_but_not_at_the_top() {
    let mut b = Builder::new(100);
    b.section(&["One"]);
    b.gauge("a", "h", &[], 1);
    b.section(&["Two"]);
    b.gauge("b", "h", &[], 1);
    let out = text(&b.finish(), Format::Prometheus);
    assert!(out.starts_with("# One\n"));
    assert!(out.contains("a 1\n\n# Two\n"));
}

#[test]
fn a_histogram_is_cumulative_with_inf_sum_and_count() {
    let mut h = Histogram::new(&[0.1, 1.0]).expect("bounds");
    for v in [0.05, 0.5, 5.0] {
        h.observe(v);
    }
    let mut b = Builder::new(100);
    b.histogram("oxrtc_latency_seconds", "l", &[("route", "/x")], &h);
    let out = text(&b.finish(), Format::OpenMetrics);
    assert!(out.contains("oxrtc_latency_seconds_bucket{route=\"/x\",le=\"0.1\"} 1\n"));
    assert!(out.contains("oxrtc_latency_seconds_bucket{route=\"/x\",le=\"1\"} 2\n"));
    assert!(out.contains("oxrtc_latency_seconds_bucket{route=\"/x\",le=\"+Inf\"} 3\n"));
    assert!(out.contains("oxrtc_latency_seconds_sum{route=\"/x\"} 5.55\n"));
    assert!(out.contains("oxrtc_latency_seconds_count{route=\"/x\"} 3\n"));
    assert!(out.contains("# TYPE oxrtc_latency_seconds histogram\n"));
}

#[test]
fn floats_are_written_the_way_both_formats_read_them() {
    assert_eq!(float(f64::NAN), "NaN");
    assert_eq!(float(f64::INFINITY), "+Inf");
    assert_eq!(float(f64::NEG_INFINITY), "-Inf");
    assert_eq!(float(0.0), "0");
    assert_eq!(float(1.0), "1");
    assert_eq!(float(0.1), "0.1");
    assert_eq!(float(-2.5), "-2.5");
    assert_eq!(float(1e300), "1e300");
    assert_eq!(float(1.5e-9), "1.5e-9");
    assert_eq!(float(123_456_789.25), "123456789.25");
}

#[test]
fn a_gauge_may_carry_nan_and_infinity() {
    let mut b = Builder::new(10);
    b.gauge_f("g", "h", &[("a", "1")], f64::NAN);
    b.gauge_f("g", "h", &[("a", "2")], f64::NEG_INFINITY);
    let out = text(&b.finish(), Format::Prometheus);
    assert!(out.contains("g{a=\"1\"} NaN\n") && out.contains("g{a=\"2\"} -Inf\n"));
}

#[test]
fn the_content_types_name_their_version() {
    assert!(Format::Prometheus.content_type().contains("version=0.0.4"));
    assert!(Format::OpenMetrics.content_type().starts_with("application/openmetrics-text"));
}
