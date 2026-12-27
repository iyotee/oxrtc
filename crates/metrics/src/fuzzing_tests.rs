use super::*;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn every_offered_series_is_accounted_for_and_the_page_reads(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        prop_assert_eq!(metrics_render(&data), Ok(()));
    }

    #[test]
    fn a_scrape_query_and_its_headers_never_break_an_invariant(data in proptest::collection::vec(any::<u8>(), 0..1024)) {
        prop_assert_eq!(metrics_query(&data), Ok(()));
    }

    #[test]
    fn any_label_value_makes_one_line_per_sample(value in ".{0,600}", name in "[a-z]{1,8}") {
        let mut b = Builder::new(10);
        b.gauge(&name, "h", &[("l", &value), ("m", "x")], 1);
        b.gauge(&name, "h", &[("l", "second"), ("m", &value)], 2);
        let page = b.finish();
        for format in [Format::Prometheus, Format::OpenMetrics] {
            let text = String::from_utf8(render(&page, format)).expect("utf-8");
            let samples = text.lines().filter(|l| !l.starts_with('#')).count();
            prop_assert_eq!(samples, 2);
            prop_assert!(check_text(&text, format == Format::OpenMetrics).is_ok());
        }
    }
}

#[test]
fn the_seeds_of_the_corpus_pass() {
    assert_eq!(metrics_render(&[]), Ok(()));
    assert_eq!(metrics_render(&[0xff; 600]), Ok(()));
    assert_eq!(metrics_query(b"type=rtsp_sessions&rtsp_session=%41%42\0application/openmetrics-text\0gzip"), Ok(()));
    assert_eq!(metrics_query(b"%zz&path=%e9&type=\xff"), Ok(()));
}

#[test]
fn the_reader_refuses_what_the_writer_must_never_write() {
    assert!(check_text("a{l=\"x\ny\"} 1\n", false).is_err(), "a raw line feed splits the sample");
    assert!(check_sample("a{l=\"x\\q\"} 1").is_err());
    assert!(check_sample("a{l=\"unclosed} 1").is_err());
    assert!(check_sample("a{9l=\"x\"} 1").is_err());
    assert!(check_sample("a{l=\"x\"} one").is_err());
    assert!(check_sample("a{l=\"x\\\"y\",m=\"\\\\\"} 1").is_ok());
}
