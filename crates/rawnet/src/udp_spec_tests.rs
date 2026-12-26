use super::*;

fn plan(raw: &str) -> Result<UdpPlan, SpecError> {
    UdpPlan::parse(&SourceSpec::parse(raw).unwrap(), 4096)
}

fn message(raw: &str) -> String {
    plan(raw).unwrap_err().to_string()
}

#[test]
fn a_bare_address_is_a_transport_stream_with_the_defaults() {
    for raw in ["udp://0.0.0.0:1234", "udp+mpegts://0.0.0.0:1234"] {
        let plan = plan(raw).unwrap();
        assert_eq!(plan.addr, "0.0.0.0:1234".parse().unwrap());
        assert!(plan.is_ts());
        assert_eq!(
            (plan.source, plan.rcvbuf_kib, plan.max_pps, plan.timeout, plan.probe_ms, plan.program),
            (None, 4096, DEFAULT_MAX_PPS, None, DEFAULT_PROBE_MS, None)
        );
    }
}

#[test]
fn the_query_is_mediamtxs_and_the_fragments_say_the_same() {
    let a = plan("udp://239.1.2.3:1234?source=10.0.0.5&interface=all").unwrap();
    let b = plan("udp://239.1.2.3:1234#source=10.0.0.5#interface=all").unwrap();
    assert_eq!(a.source, Some("10.0.0.5".parse().unwrap()));
    assert_eq!((a.source, a.interface.clone()), (b.source, b.interface.clone()));
    assert!(plan("udp://239.1.2.3:1234?source=10.0.0.5#source=10.0.0.5").is_ok());
}

#[test]
fn a_query_and_a_fragment_that_disagree_are_refused() {
    let said = message("udp://239.1.2.3:1234?source=10.0.0.5#source=10.0.0.6");
    assert!(said.contains("two different things"), "{said}");
    assert!(!said.contains("10.0.0.6"));
}

#[test]
fn the_fragments_set_the_bounds_of_the_run() {
    let plan = plan("udp://[::1]:1234#buffer=512#timeout=5#program=3#probe=2500#max_pps=900").unwrap();
    assert_eq!((plan.rcvbuf_kib, plan.program, plan.probe_ms, plan.max_pps), (512, Some(3), 2500, 900));
    assert_eq!(plan.timeout, Some(Duration::from_secs(5)));
}

#[test]
fn a_raw_bitstream_is_asked_for_with_a_format() {
    let plan = plan("udp://127.0.0.1:5000#format=h264#fps=25").unwrap();
    assert!(!plan.is_ts());
    assert_eq!((plan.format, plan.fps), (Format::H264, Some((25, 1))));
    assert_eq!(super::fps("30000/1001").unwrap(), (30_000, 1001));
}

#[test]
fn what_cannot_be_read_is_refused_with_a_reason() {
    for (raw, wanted) in [
        ("udp://example.com:1234", "IP address"),
        ("udp://127.0.0.1:0", "port must not be 0"),
        ("udp://127.0.0.1", "IP address"),
        ("udp://127.0.0.1:1234?source=nobody", "source is not an IP"),
        ("udp://127.0.0.1:1234#probe=5", "#probe is"),
        ("udp://127.0.0.1:1234#probe=999999", "#probe is"),
        ("udp://127.0.0.1:1234#buffer=99999999", "#buffer is at most"),
        ("udp://127.0.0.1:1234#program=x", "#program is not a valid number"),
        ("udp://127.0.0.1:1234#format=nosuch", "unknown format"),
        ("udp+mpegts://127.0.0.1:1234#format=h264", "udp+mpegts:// carries MPEG-TS"),
        ("udp://127.0.0.1:1234#format=h264#program=1", "#program= selects"),
        ("udp://127.0.0.1:1234#format=h264#fps=0", "#fps is a rate"),
        ("udp://127.0.0.1:1234#timeout=0", "#timeout"),
    ] {
        let said = message(raw);
        assert!(said.contains(wanted), "{raw}: {said}");
    }
}
