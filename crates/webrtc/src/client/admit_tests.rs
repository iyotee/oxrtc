use super::*;

fn line(address: &str, port: u16) -> String {
    format!("candidate:1 1 UDP 2130706431 {address} {port} typ host")
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// One address of each class, v4 and v6.
const SAMPLES: [(&str, Class); 12] = [
    ("93.184.216.34", Class::Public),
    ("2606:2800:220:1::1", Class::Public),
    ("192.168.1.20", Class::Private),
    ("10.1.2.3", Class::Private),
    ("100.64.0.9", Class::Private),
    ("fd12:3456::1", Class::Private),
    ("169.254.10.10", Class::LinkLocal),
    ("fe80::1", Class::LinkLocal),
    ("127.0.0.1", Class::Loopback),
    ("127.8.9.10", Class::Loopback),
    ("::1", Class::Loopback),
    ("::ffff:127.0.0.1", Class::Loopback),
];

#[test]
fn classes_are_read_from_the_address_and_mapped_v4_is_v4() {
    for (text, class) in SAMPLES {
        assert_eq!(class_of(ip(text)), class, "{text}");
    }
    assert_eq!(class_of(ip("::ffff:192.168.0.1")), Class::Private);
    assert_eq!(class_of(ip("::ffff:8.8.8.8")), Class::Public);
    assert_eq!(class_of(ip("172.15.0.1")), Class::Public, "172.16/12 starts at 16");
    assert_eq!(class_of(ip("172.31.255.1")), Class::Private);
    assert_eq!(class_of(ip("100.128.0.1")), Class::Public, "100.64/10 ends at 127");
}

/// Every signalling class against every candidate class: a candidate is
/// taken exactly when it is not more internal than the signalling host.
#[test]
fn a_candidate_more_internal_than_the_signalling_host_is_refused() {
    for (signalling, ceiling) in SAMPLES {
        let strict = Admission::new(Some(ip(signalling)), false);
        let any = Admission::new(Some(ip(signalling)), true);
        for (candidate, class) in SAMPLES {
            let verdict = strict.check(&line(candidate, 4000));
            if class <= ceiling {
                assert_eq!(verdict, Ok(()), "{candidate} from a signalling host {signalling}");
            } else {
                assert_eq!(verdict, Err(Refusal::MoreInternal(class)), "{candidate} from {signalling}");
            }
            assert_eq!(any.check(&line(candidate, 4000)), Ok(()), "#candidates=any takes {candidate}");
        }
    }
}

#[test]
fn an_unknown_signalling_host_is_public_the_strictest() {
    let unknown = Admission::new(None, false);
    assert_eq!(unknown.check(&line("93.184.216.34", 9)), Ok(()));
    assert_eq!(unknown.check(&line("192.168.1.1", 9)), Err(Refusal::MoreInternal(Class::Private)));
    assert_eq!(unknown.check(&line("127.0.0.1", 9)), Err(Refusal::MoreInternal(Class::Loopback)));
}

#[test]
fn what_never_connects_is_refused_even_with_any() {
    let any = Admission::new(Some(ip("127.0.0.1")), true);
    assert_eq!(any.check(&line("93.184.216.34", 0)), Err(Refusal::Port));
    for unspecified in ["0.0.0.0", "::", "0.1.2.3"] {
        assert_eq!(any.check(&line(unspecified, 4000)), Err(Refusal::Unspecified), "{unspecified}");
    }
    for multicast in ["224.0.0.251", "239.255.255.250", "ff02::fb", "255.255.255.255"] {
        assert_eq!(any.check(&line(multicast, 4000)), Err(Refusal::Multicast), "{multicast}");
    }
    for name in ["3f2a9c1e-77.local", "camera.example.net", "localhost", "1.2.3"] {
        assert_eq!(any.check(&line(name, 4000)), Err(Refusal::Name), "{name}");
    }
}

#[test]
fn the_metadata_address_only_when_the_signalling_host_is_it() {
    let metadata = line("169.254.169.254", 80);
    for signalling in ["93.184.216.34", "192.168.1.5", "169.254.10.10", "127.0.0.1"] {
        for any in [false, true] {
            assert_eq!(Admission::new(Some(ip(signalling)), any).check(&metadata), Err(Refusal::Metadata));
        }
    }
    assert_eq!(Admission::new(Some(ip("169.254.169.254")), false).check(&metadata), Ok(()));
    assert_eq!(Admission::new(Some(ip("::ffff:169.254.169.254")), false).check(&metadata), Ok(()));
    let v6 = line("fd00:ec2::254", 80);
    assert_eq!(Admission::new(Some(ip("fd12::1")), true).check(&v6), Err(Refusal::Metadata));
    assert_eq!(Admission::new(Some(ip("fd00:ec2::254")), false).check(&v6), Ok(()));
}

#[test]
fn a_line_that_is_not_a_candidate_is_malformed() {
    let a = Admission::new(Some(ip("127.0.0.1")), true);
    for text in [
        "",
        "candidate:",
        "foo",
        "candidate:1 1 UDP 1 127.0.0.1",
        "candidate:1 1 UDP 1 127.0.0.1 99999 typ host",
        "candidate:1 1 UDP 1 127.0.0.1 -1 typ host",
        "candidate:1 1 UDP 1 127.0.0.1 9 type host",
        "candidate:1 1 UDP 1 127.0.0.1 9 typ",
    ] {
        assert_eq!(a.check(text), Err(Refusal::Malformed), "{text:?}");
    }
    assert_eq!(a.check("a=candidate:1 1 UDP 1 127.0.0.1 9 typ host"), Ok(()), "the attribute prefix is allowed");
    assert_eq!(a.check("candidate:2 1 TCP 1 127.0.0.1 9 typ host tcptype passive"), Ok(()));
    assert_eq!(a.check("candidate:3 1 UDP 1 127.0.0.1 9 typ srflx raddr 10.0.0.1 rport 5"), Ok(()));
}

#[test]
fn a_session_takes_at_most_its_bound_and_counts_every_refusal() {
    let mut admission = Admission::new(Some(ip("93.184.216.34")), false);
    for port in 1..=MAX_CANDIDATES_PER_SESSION {
        assert_eq!(admission.admit(&line("93.184.216.34", u16::try_from(port).unwrap())), Ok(()));
    }
    assert_eq!(admission.admit(&line("93.184.216.34", 4000)), Err(Refusal::TooMany));
    assert_eq!(admission.admit(&line("10.0.0.1", 4000)), Err(Refusal::MoreInternal(Class::Private)));
    assert_eq!((admission.taken(), admission.refused()), (MAX_CANDIDATES_PER_SESSION, 2));
}

#[test]
fn an_sdp_loses_only_the_candidates_refused() {
    let sdp = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
a=candidate:1 1 UDP 1 93.184.216.34 5000 typ host\r\n\
a=candidate:2 1 UDP 1 127.0.0.1 6379 typ host\r\n\
a=candidate:3 1 UDP 1 abc.local 5000 typ host\r\n\
a=end-of-candidates\r\n";
    let mut admission = Admission::new(Some(ip("93.184.216.34")), false);
    assert_eq!(
        admission.filter_sdp(sdp),
        "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n\
a=candidate:1 1 UDP 1 93.184.216.34 5000 typ host\r\na=end-of-candidates\r\n"
    );
    assert_eq!((admission.taken(), admission.refused()), (1, 2));
    let mut loopback = Admission::new(Some(ip("127.0.0.1")), false);
    let kept = loopback.filter_sdp(sdp);
    assert!(kept.contains("127.0.0.1 6379") && !kept.contains("abc.local"));
    let mut bare = Admission::new(None, false);
    assert_eq!(bare.filter_sdp("a=mid:0\n"), "a=mid:0\n", "an SDP with no candidates is unchanged");
}

#[test]
fn a_candidate_behind_a_lone_cr_is_filtered_though_str0m_refuses_such_an_sdp() {
    // str0m 0.25 refuses an SDP whose lines end in a lone \r; the rule reads
    // the lone \r as a line end all the same, so a reader that accepted it
    // would not find a candidate that `\n`-cutting hides.
    let sdp = "v=0\ra=mid:0\ra=candidate:1 1 UDP 1 93.184.216.34 5000 typ host\r\
a=candidate:2 1 UDP 1 127.0.0.1 6379 typ host\ra=candidate:3 1 UDP 1 10.0.0.9 80 typ host\n";
    let mut admission = Admission::new(Some(ip("93.184.216.34")), false);
    assert_eq!(admission.filter_sdp(sdp), "v=0\ra=mid:0\ra=candidate:1 1 UDP 1 93.184.216.34 5000 typ host\r");
    assert_eq!((admission.taken(), admission.refused()), (1, 2));
}

#[test]
fn lines_are_cut_at_each_of_the_three_ends_and_lose_nothing() {
    for sdp in ["", "a\r\nb\nc\rd", "\r\r\n\n\r", "a=x\r\n\r\n", "no end", "é\rü\r\n"] {
        let lines: Vec<&str> = lines_of(sdp).collect();
        assert_eq!(lines.concat(), sdp);
        assert!(lines.iter().all(|l| !l.is_empty()));
        assert!(lines.iter().all(|l| {
            l.find(['\r', '\n']).is_none_or(|at| at + 1 == l.len() || l.ends_with("\r\n") && at + 2 == l.len())
        }));
    }
    assert_eq!(lines_of("a\r\nb\rc\n").collect::<Vec<_>>(), ["a\r\n", "b\r", "c\n"]);
}

#[test]
fn a_name_that_resolves_to_several_addresses_stands_for_its_strictest() {
    let loopback = ip("127.0.0.1");
    let public = ip("93.184.216.34");
    assert_eq!(strictest([loopback, public]), Some(public));
    assert_eq!(strictest([public, loopback]), Some(public));
    assert_eq!(strictest([ip("10.0.0.2"), ip("fe80::1")]), Some(ip("10.0.0.2")));
    assert_eq!(strictest([loopback]), Some(loopback));
    assert_eq!(strictest([]), None);
}
