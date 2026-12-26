use super::*;

fn ts(packets: usize) -> Vec<u8> {
    let mut data = vec![0xAA; 188 * packets];
    for packet in data.chunks_mut(188) {
        packet[0] = 0x47;
    }
    data
}

fn from(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

fn lock() -> SenderLock {
    SenderLock::new(Format::MpegTs { stride: 188 }, 1000)
}

#[test]
fn whole_packets_with_their_sync_bytes_are_a_transport_stream() {
    assert!(is_ts_datagram(&ts(1)));
    assert!(is_ts_datagram(&ts(7)));
    let mut m2ts = vec![0; 192 * 3];
    for packet in m2ts.chunks_mut(192) {
        packet[4] = 0x47;
    }
    assert!(is_ts_datagram(&m2ts));
    let mut rs = ts(1);
    rs.resize(204, 0);
    assert!(is_ts_datagram(&rs));
    for bad in [vec![], vec![0x47; 187], ts(7)[..1315].to_vec(), vec![0; 188], b"GET / HTTP/1.1\r\n".to_vec()] {
        assert!(!is_ts_datagram(&bad), "{} bytes", bad.len());
    }
    let mut broken = ts(7);
    broken[188 * 3] = 0x00;
    assert!(!is_ts_datagram(&broken));
}

#[test]
fn the_first_sender_of_the_format_holds_the_stream() {
    let (mut lock, now) = (lock(), Instant::now());
    assert_eq!(lock.admit(now, from(1), b"not a transport stream"), Admit::NotTheFormat);
    assert_eq!(lock.sender(), None);
    assert_eq!(lock.admit(now, from(2), &ts(7)), Admit::Take);
    assert_eq!(lock.admit(now, from(3), &ts(7)), Admit::Other);
    assert_eq!(lock.admit(now, from(2), &ts(7)), Admit::Take);
    // The holder's own junk is let through to the demuxer, which resyncs.
    assert_eq!(lock.admit(now, from(2), b"junk"), Admit::Take);
    let turned = lock.turned();
    assert_eq!((turned.not_the_format, turned.other_sender, turned.shed, turned.takeovers), (1, 1, 0, 0));
}

#[test]
fn a_silent_sender_is_replaced_and_one_that_talks_is_not() {
    let (mut lock, start) = (lock(), Instant::now());
    assert_eq!(lock.admit(start, from(2), &ts(7)), Admit::Take);
    let almost = start + RELEASE_AFTER - Duration::from_millis(1);
    assert_eq!(lock.admit(almost, from(3), &ts(7)), Admit::Other);
    let later = start + RELEASE_AFTER;
    assert_eq!(lock.admit(later, from(3), &ts(7)), Admit::Take);
    assert_eq!(lock.sender(), Some(from(3)));
    assert_eq!(lock.admit(later, from(2), &ts(7)), Admit::Other);
    assert_eq!(lock.turned().takeovers, 1);
}

#[test]
fn the_holder_that_comes_back_after_a_silence_keeps_its_place() {
    let (mut lock, start) = (lock(), Instant::now());
    assert_eq!(lock.admit(start, from(2), &ts(7)), Admit::Take);
    assert_eq!(lock.admit(start + Duration::from_secs(60), from(2), &ts(7)), Admit::Take);
    assert_eq!(lock.turned().takeovers, 0);
}

#[test]
fn a_silent_sender_is_not_replaced_by_something_that_is_not_a_stream() {
    let (mut lock, start) = (lock(), Instant::now());
    assert_eq!(lock.admit(start, from(2), &ts(7)), Admit::Take);
    assert_eq!(lock.admit(start + Duration::from_secs(5), from(3), b"hello"), Admit::NotTheFormat);
    assert_eq!(lock.sender(), None);
}

#[test]
fn a_bitstream_has_no_mark_so_the_first_sender_with_bytes_holds_it() {
    let mut lock = SenderLock::new(Format::H264, 1000);
    assert_eq!(lock.admit(Instant::now(), from(9), b"\x00\x00\x00\x01"), Admit::Take);
}

#[test]
fn a_flood_past_the_ceiling_is_shed_and_counted_and_the_next_second_is_open() {
    let (mut lock, start) = (SenderLock::new(Format::MpegTs { stride: 188 }, 3), Instant::now());
    let verdicts: Vec<Admit> = (0..5).map(|_| lock.admit(start, from(2), &ts(1))).collect();
    assert_eq!(verdicts, [Admit::Take, Admit::Take, Admit::Take, Admit::Shed, Admit::Shed]);
    assert_eq!(lock.turned().shed, 2);
    assert_eq!(lock.admit(start + Duration::from_millis(1100), from(2), &ts(1)), Admit::Take);
}
