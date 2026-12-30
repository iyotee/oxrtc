use super::*;

const PWD: &str = "abcdefghijklmnopqrstuv+/";

#[test]
fn the_credentials_of_a_restart_are_checked_before_they_are_written_into_an_sdp() {
    assert_eq!(credentials("Ab1+", Some(PWD)).unwrap(), ("Ab1+", PWD));
    for (ufrag, pwd) in [
        ("abc", Some(PWD)),
        ("abcd", None),
        ("abcd", Some("short")),
        ("ab cd", Some(PWD)),
        ("abcd\r\na=x", Some(PWD)),
        ("abcd", Some("abcdefghijklmnopqrstuv w")),
    ] {
        assert!(matches!(credentials(ufrag, pwd), Err(ResourceError::BadFragment(_))), "{ufrag:?} {pwd:?}");
    }
    assert!(credentials(&"a".repeat(257), Some(PWD)).is_err());
}

#[test]
fn the_offer_is_written_again_with_the_new_credentials_and_none_of_its_old_candidates() {
    let offer = "v=0\r\na=ice-ufrag:old\r\nm=video 9 X 96\r\na=ice-ufrag:old\r\na=ice-pwd:oldpwd\r\n\
                 a=candidate:1 1 udp 1 10.0.0.1 9 typ host\r\na=end-of-candidates\r\na=mid:0\r\n";
    assert_eq!(
        with_credentials(offer, "newu", "newp"),
        "v=0\r\na=ice-ufrag:newu\r\nm=video 9 X 96\r\na=ice-ufrag:newu\r\na=ice-pwd:newp\r\na=mid:0\r\n"
    );
}

#[test]
fn the_fragment_of_an_answer_holds_its_credentials_and_each_candidate_once() {
    let answer = "v=0\r\na=ice-lite\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=ice-ufrag:uf\r\na=ice-pwd:pw\r\n\
                  a=candidate:1 1 udp 1 10.0.0.1 9 typ host\r\na=mid:0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n\
                  a=ice-ufrag:uf\r\na=candidate:1 1 udp 1 10.0.0.1 9 typ host\r\na=mid:1\r\n";
    let restart = answer_fragment(answer).unwrap();
    assert_eq!(restart.ufrag, "uf");
    assert_eq!(
        restart.fragment,
        "a=ice-lite\r\na=ice-options:trickle ice2\r\na=ice-ufrag:uf\r\na=ice-pwd:pw\r\n\
         m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\na=candidate:1 1 udp 1 10.0.0.1 9 typ host\r\n\
         a=end-of-candidates\r\n"
    );
    assert_eq!(answer_fragment("v=0\r\n"), None);
}
