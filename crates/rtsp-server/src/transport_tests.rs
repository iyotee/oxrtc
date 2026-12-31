use super::*;

const ALL: [LowerTransport; 3] = [LowerTransport::Tcp, LowerTransport::Udp, LowerTransport::Multicast];

fn one(value: &str) -> Offer {
    let mut offers = parse(value).unwrap_or_else(|why| panic!("{value}: {why:?}"));
    assert_eq!(offers.len(), 1, "{value}");
    offers.remove(0)
}

#[test]
fn a_tcp_offer_is_read_whole() {
    let offer = one("RTP/AVP/TCP;unicast;interleaved=2-3;ssrc=DEADBEEF;mode=play");
    assert_eq!(offer.lower, Some(LowerTransport::Tcp));
    assert_eq!(offer.profile, Profile::Avp);
    assert_eq!(offer.channels, Some((2, 3)));
    assert_eq!(offer.ssrc, Some(0xDEAD_BEEF));
    assert!(offer.mode_play && !offer.mode_record);
}

#[test]
fn udp_unicast_udp_multicast_and_srtp_are_told_apart() {
    let udp = one("RTP/AVP;unicast;client_port=5000-5001");
    assert_eq!((udp.lower, udp.client_ports), (Some(LowerTransport::Udp), Some((5000, 5001))));
    assert_eq!(one("RTP/AVP/UDP;unicast;client_port=5000").client_ports, Some((5000, 5001)), "a lone port is a pair");
    let multicast = one("RTP/AVP;multicast;destination=224.2.0.1;port=5000-5001;ttl=16;source=10.0.0.1");
    assert_eq!(multicast.lower, Some(LowerTransport::Multicast));
    assert_eq!(multicast.destination, Some("224.2.0.1".parse().unwrap()));
    assert_eq!((multicast.ttl, multicast.source), (Some(16), Some("10.0.0.1".parse().unwrap())));
    assert_eq!(one("RTP/AVP;unicast;multicast").lower, Some(LowerTransport::Udp), "unicast wins");
    assert_eq!(one("RTP/AVP;unicast;server_port=6000-6001").server_ports, Some((6000, 6001)));
    assert_eq!(one("RTP/SAVP/TCP;unicast;interleaved=0-1").profile, Profile::Savp);
    assert_eq!(one("RTP/AVPF/TCP;interleaved=0-1").profile, Profile::Other);
    assert_eq!(one("RAW/RAW/UDP;unicast").lower, None, "a transport this server does not know");
    assert_eq!(one("RTP/AVP/SCTP;unicast").lower, None);
}

#[test]
fn the_list_keeps_the_clients_order_and_a_quote_keeps_a_comma() {
    let offers = parse("RTP/AVP;unicast;client_port=5000-5001, RTP/AVP/TCP;unicast;interleaved=0-1").unwrap();
    let lowers: Vec<_> = offers.iter().map(|o| o.lower).collect();
    assert_eq!(lowers, [Some(LowerTransport::Udp), Some(LowerTransport::Tcp)]);
    let both = one("RTP/AVP/TCP;interleaved=0-1;mode=\"PLAY,RECORD\"");
    assert!(both.mode_play && both.mode_record);
    assert_eq!(one("rtp/avp/tcp;INTERLEAVED=0-1;Mode=Record").channels, Some((0, 1)), "case is not meaning");
}

#[test]
fn what_rtsp_types_panics_on_is_a_refusal_here() {
    // `rtsp-types` asserts and slices on each of these; here they are 400.
    for value in
        ["RTP/AVP/TCP;mode=\"", "RTP/AVP;dest_addr=\"", "RTP/AVP;dest_addr=\"\\\"", "RTP/AVP;mode=\"PLAY", "\""]
    {
        assert_eq!(parse(value), Err(Bad::NotWellFormed), "{value}");
    }
}

#[test]
fn an_empty_value_and_a_stray_comma_are_no_offer() {
    for value in ["", "  ", ",", "RTP/AVP/TCP;interleaved=0-1,", ",RTP/AVP/TCP", "RTP/AVP/TCP,,RTP/AVP"] {
        assert_eq!(parse(value), Err(Bad::NotWellFormed), "{value:?}");
    }
}

#[test]
fn the_header_and_the_list_are_bounded() {
    let offer = "RTP/AVP;unicast;client_port=5000-5001";
    let eight = [offer; MAX_OFFERS].join(",");
    assert_eq!(parse(&eight).map(|o| o.len()), Ok(MAX_OFFERS));
    let nine = [offer; MAX_OFFERS + 1].join(",");
    assert_eq!(parse(&nine), Err(Bad::TooMany));
    let at_the_cap =
        format!("RTP/AVP/TCP;interleaved=0-1;{}", "x".repeat(MAX_HEADER_BYTES - "RTP/AVP/TCP;interleaved=0-1;".len()));
    assert_eq!(at_the_cap.len(), MAX_HEADER_BYTES);
    assert!(parse(&at_the_cap).is_ok());
    assert_eq!(parse(&format!("{at_the_cap}x")), Err(Bad::TooLong));
}

#[test]
fn channels_and_ports_that_are_no_pair_are_refused() {
    for value in [
        "RTP/AVP/TCP;interleaved=255",
        "RTP/AVP/TCP;interleaved=2-2",
        "RTP/AVP/TCP;interleaved=3-2",
        "RTP/AVP/TCP;interleaved=300-301",
        "RTP/AVP/TCP;interleaved=255-256",
        "RTP/AVP/TCP;interleaved=-1",
        "RTP/AVP/TCP;interleaved=",
        "RTP/AVP/TCP;interleaved",
    ] {
        assert_eq!(parse(value), Err(Bad::Channels), "{value}");
    }
    for value in [
        "RTP/AVP;client_port=0-1",
        "RTP/AVP;client_port=65535",
        "RTP/AVP;client_port=5001-5000",
        "RTP/AVP;server_port=70000-1",
    ] {
        assert_eq!(parse(value), Err(Bad::Ports), "{value}");
    }
    assert_eq!(one("RTP/AVP/TCP;interleaved=254").channels, Some((254, 255)));
    assert_eq!(one("RTP/AVP/TCP;interleaved=4-7").channels, Some((4, 7)));
}

#[test]
fn control_bytes_and_non_ascii_are_not_a_header() {
    for value in ["RTP/AVP/TCP;interleaved=0-1\r\nX: y", "RTP/AVP/TCP\0", "RTP/AVP/TCP;x=\u{e9}"] {
        assert_eq!(parse(value), Err(Bad::NotWellFormed), "{value:?}");
    }
}

#[test]
fn the_first_offer_the_server_allows_and_runs_is_taken() {
    let udp_first = parse("RTP/AVP;unicast;client_port=5000-5001,RTP/AVP/TCP;unicast;interleaved=0-1").unwrap();
    // UDP is allowed but does not run yet: the TCP offer behind it is taken.
    let chosen = choose(&udp_first, &ALL, Role::Reader).unwrap();
    assert_eq!(chosen.lower, Some(LowerTransport::Tcp));
    // TCP not allowed: nothing is, and that is a 461.
    assert_eq!(choose(&udp_first, &[LowerTransport::Udp, LowerTransport::Multicast], Role::Reader), None);
    assert_eq!(choose(&udp_first[..1], &[LowerTransport::Tcp], Role::Reader), None);
    // Two TCP offers: the client's first.
    let two = parse("RTP/AVP/TCP;interleaved=4-5,RTP/AVP/TCP;interleaved=0-1").unwrap();
    assert_eq!(choose(&two, &ALL, Role::Reader).unwrap().channels, Some((4, 5)));
    // SRTP, feedback and unknown profiles are not what this server answers.
    let secure = parse("RTP/SAVP/TCP;interleaved=0-1,RTP/AVPF/TCP;interleaved=0-1").unwrap();
    assert_eq!(choose(&secure, &ALL, Role::Reader), None);
    assert_eq!(choose(&[], &ALL, Role::Reader), None);
}

#[test]
fn a_mode_is_the_other_ends() {
    let record = parse("RTP/AVP/TCP;interleaved=0-1;mode=record").unwrap();
    let play = parse("RTP/AVP/TCP;interleaved=0-1;mode=PLAY").unwrap();
    let none = parse("RTP/AVP/TCP;interleaved=0-1").unwrap();
    assert_eq!(choose(&record, &ALL, Role::Reader), None, "a reader does not RECORD");
    assert!(choose(&record, &ALL, Role::Publisher).is_some());
    assert!(choose(&play, &ALL, Role::Reader).is_some());
    assert_eq!(choose(&play, &ALL, Role::Publisher), None, "a publisher does not PLAY");
    assert!(choose(&none, &ALL, Role::Reader).is_some() && choose(&none, &ALL, Role::Publisher).is_some());
}

#[test]
fn channels_are_the_clients_or_the_lowest_free_pair() {
    assert_eq!(assign_channels(None, &[]), Some((0, 1)));
    assert_eq!(assign_channels(None, &[(0, 1)]), Some((2, 3)));
    assert_eq!(assign_channels(None, &[(2, 3)]), Some((0, 1)), "a hole is filled");
    assert_eq!(assign_channels(Some((4, 5)), &[(0, 1)]), Some((4, 5)));
    assert_eq!(assign_channels(Some((1, 2)), &[(0, 1)]), None, "overlap by one");
    assert_eq!(assign_channels(Some((0, 3)), &[(2, 3)]), None, "a span holds the other's pair");
    assert_eq!(assign_channels(Some((2, 3)), &[(0, 5)]), None, "inside a span");
    assert_eq!(assign_channels(Some((0, 1)), &[(2, 3)]), Some((0, 1)));
    let all: Vec<(u8, u8)> = (0..=127u8).map(|n| (n * 2, n * 2 + 1)).collect();
    assert_eq!(assign_channels(None, &all), None, "no pair left");
}

#[test]
fn an_answer_is_numbers_and_reads_back() {
    let reader = tcp_answer((2, 3), Some(0xAB), Role::Reader);
    assert_eq!(reader, "RTP/AVP/TCP;unicast;interleaved=2-3;ssrc=000000AB;mode=play");
    assert_eq!(tcp_answer((0, 1), None, Role::Publisher), "RTP/AVP/TCP;unicast;interleaved=0-1;mode=record");
    let back = one(&reader);
    assert_eq!((back.channels, back.ssrc, back.mode_play), (Some((2, 3)), Some(0xAB), true));
}

#[test]
fn nothing_of_the_offer_text_is_written_back() {
    // The destination, the source and any parameter this server does not know
    // carry text a client chose; the answer is made of the channels alone.
    let offers = parse(
        "RTP/AVP/TCP;unicast;interleaved=0-1;destination=evil.example;source=\"x\\r\\nSet-Cookie: a\";x-y=%0d%0a",
    )
    .unwrap();
    let offer = choose(&offers, &ALL, Role::Reader).unwrap();
    assert_eq!((offer.destination, offer.source), (None, None), "an address or nothing");
    let channels = assign_channels(offer.channels, &[]).unwrap();
    assert_eq!(
        tcp_answer(channels, Some(1), Role::Reader),
        "RTP/AVP/TCP;unicast;interleaved=0-1;ssrc=00000001;mode=play"
    );
}

#[test]
fn a_server_that_runs_udp_takes_it_where_the_client_asks_for_it_first() {
    let running = [LowerTransport::Tcp, LowerTransport::Udp];
    let udp_first = parse("RTP/AVP/UDP;unicast;client_port=5000-5001, RTP/AVP/TCP;unicast;interleaved=4-5").unwrap();
    let chosen = choose_among(&udp_first, &ALL, &running, Role::Reader).unwrap();
    assert_eq!((chosen.lower, chosen.client_ports), (Some(LowerTransport::Udp), Some((5000, 5001))));
    // `rtsp.transports` still decides: UDP not listed, TCP is taken.
    let chosen = choose_among(&udp_first, &[LowerTransport::Tcp], &running, Role::Reader).unwrap();
    assert_eq!(chosen.lower, Some(LowerTransport::Tcp));
    // Multicast is not run.
    let multicast = parse("RTP/AVP;multicast").unwrap();
    assert_eq!(choose_among(&multicast, &ALL, &running, Role::Reader), None);
}

#[test]
fn a_list_without_tcp_holds_for_the_network_and_not_for_this_machine() {
    let udp = [LowerTransport::Udp];
    for far in ["192.168.1.9", "2001:db8::1", "::ffff:192.168.1.9"] {
        assert_eq!(listed_for(&udp, far.parse().unwrap()), udp, "{far}");
    }
    for near in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
        assert_eq!(listed_for(&udp, near.parse().unwrap()), [LowerTransport::Udp, LowerTransport::Tcp], "{near}");
    }
    // TCP listed already: not listed twice.
    assert_eq!(listed_for(&ALL, "127.0.0.1".parse().unwrap()), ALL);
}

#[test]
fn the_udp_answer_is_the_clients_ports_the_servers_pair_and_the_ssrc() {
    assert_eq!(
        udp_answer((5000, 5001), (8000, 8001), 0xAB),
        "RTP/AVP;unicast;client_port=5000-5001;server_port=8000-8001;ssrc=000000AB;mode=play"
    );
}
