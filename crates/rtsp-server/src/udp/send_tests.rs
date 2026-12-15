use super::*;

fn frame(channel: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![b'$', channel];
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn an_item_is_cut_into_its_packets() {
    let mut item = frame(0, b"one");
    item.extend(frame(1, b"report"));
    item.extend(frame(0, b""));
    let got: Vec<_> = packets(&item).collect();
    assert_eq!(got, vec![(0, &b"one"[..]), (1, &b"report"[..]), (0, &b""[..])]);
}

#[test]
fn what_is_no_frame_ends_the_cutting() {
    let mut item = frame(0, b"one");
    item.extend_from_slice(b"junk after");
    assert_eq!(packets(&item).count(), 1);
    let mut cut = frame(0, b"two");
    cut.pop();
    assert_eq!(packets(&cut).count(), 0, "a frame whose payload is cut short is not sent");
    assert_eq!(packets(&[]).count(), 0);
    assert_eq!(packets(&[b'$', 0, 0xff, 0xff, 1]).count(), 0, "a length past the data");
}

#[test]
fn the_burst_goes_at_once_and_the_rest_at_the_rate() {
    let start = Instant::now();
    let mut pacer = Pacer::new(10_000, 1_000_000, start);
    // Ten packets of 1000 bytes: the bucket holds them all.
    for _ in 0..10 {
        assert_eq!(pacer.charge(1000, start), Duration::ZERO);
    }
    // The eleventh is 1000 bytes in debt: 1 ms at a megabyte a second.
    let wait = pacer.charge(1000, start);
    assert!((wait.as_secs_f64() - 0.001).abs() < 1e-6, "{wait:?}");
    // The twelfth owes the eleventh's as well.
    let wait = pacer.charge(1000, start);
    assert!((wait.as_secs_f64() - 0.002).abs() < 1e-6, "{wait:?}");
}

#[test]
fn the_bucket_fills_with_time_but_not_past_its_size() {
    let start = Instant::now();
    let mut pacer = Pacer::new(10_000, 1_000_000, start);
    assert_eq!(pacer.charge(10_000, start), Duration::ZERO);
    // 5 ms later 5000 bytes are back.
    let later = start + Duration::from_millis(5);
    assert_eq!(pacer.charge(5000, later), Duration::ZERO);
    assert!(pacer.charge(1000, later) > Duration::ZERO);
    // A long silence refills to the size of the bucket, not beyond: a
    // keyframe after a minute is not sent whole.
    let much_later = start + Duration::from_secs(60);
    assert_eq!(pacer.charge(10_000, much_later), Duration::ZERO);
    assert!(pacer.charge(10_000, much_later) > Duration::ZERO);
}

#[test]
fn an_ipv4_client_of_an_ipv6_socket_is_sent_to_its_mapped_address() {
    let v4: IpAddr = "192.0.2.7".parse().unwrap();
    assert_eq!(target(true, v4, 5000).to_string(), "[::ffff:192.0.2.7]:5000");
    assert_eq!(target(false, v4, 5000).to_string(), "192.0.2.7:5000");
    let mapped: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
    assert_eq!(target(false, mapped, 5000).to_string(), "192.0.2.7:5000");
}
