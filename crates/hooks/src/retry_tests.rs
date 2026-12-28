#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn reply(status: u16, retry_after: Option<&str>) -> Result<HookReply, TransportError> {
    Ok(HookReply { status, retry_after: retry_after.map(str::to_owned), excerpt: Vec::new() })
}

#[test]
fn a_2xx_is_delivered_and_a_redirect_is_final_and_not_followed() {
    for code in [200, 201, 202, 204, 299] {
        assert_eq!(classify(&reply(code, None), 0), Verdict::Delivered);
    }
    for code in [301, 302, 307, 308] {
        assert_eq!(classify(&reply(code, None), 0), Verdict::Final(Failure::Status(code)));
    }
}

#[test]
fn the_retried_statuses_are_the_documented_ones_and_every_other_4xx_is_final() {
    for code in [408, 425, 429, 500, 502, 503, 504, 599] {
        assert!(
            matches!(classify(&reply(code, None), 0), Verdict::Retry { why: Failure::Status(c), .. } if c == code),
            "{code}"
        );
    }
    for code in [400, 401, 403, 404, 410, 413, 422] {
        assert_eq!(classify(&reply(code, None), 0), Verdict::Final(Failure::Status(code)), "{code}");
    }
}

#[test]
fn a_transport_failure_is_retried_unless_the_request_was_never_valid() {
    for (error, why) in [
        (TransportError::Connect, Failure::Connect),
        (TransportError::Timeout, Failure::Timeout),
        (TransportError::Reset, Failure::Reset),
        (TransportError::Protocol, Failure::Protocol),
        (TransportError::Tls("x".into()), Failure::Tls),
    ] {
        assert_eq!(classify(&Err(error), 0), Verdict::Retry { why, hint: None });
    }
    assert_eq!(classify(&Err(TransportError::Invalid("x".into())), 0), Verdict::Final(Failure::Invalid));
}

#[test]
fn retry_after_in_seconds_and_as_a_date_is_honoured() {
    assert_eq!(parse_retry_after("7", 0), Some(Duration::from_secs(7)));
    assert_eq!(parse_retry_after(" 120 ", 0), Some(Duration::from_secs(120)));
    // Sun, 06 Nov 1994 08:49:37 GMT is 784111777.
    assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_777 - 30), Some(Duration::from_secs(30)));
    assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_777 + 30), Some(Duration::ZERO));
    assert_eq!(
        classify(&reply(429, Some("3")), 0),
        Verdict::Retry { why: Failure::Status(429), hint: Some(Duration::from_secs(3)) }
    );
}

#[test]
fn a_retry_after_that_is_not_one_is_ignored() {
    for text in [
        "",
        "soon",
        "-5",
        "1.5",
        "Sun, 31 Foo 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 25:49:37 GMT",
        "Sun, 06 Nov 1994 08:49:37 UTC",
    ] {
        assert_eq!(parse_retry_after(text, 0), None, "{text}");
    }
}

#[test]
fn the_backoff_doubles_stays_within_a_quarter_and_is_capped() {
    for (failed, base) in [(1u32, 500u64), (2, 1000), (3, 2000), (4, 4000)] {
        for unit in [0.0, 0.5, 0.999] {
            let got = backoff(failed, 60_000, unit).as_millis();
            let (lo, hi) = (u128::from(base) * 75 / 100, u128::from(base) * 125 / 100);
            assert!((lo..=hi).contains(&got), "{failed} {unit}: {got}");
        }
    }
    assert_eq!(backoff(1, 60_000, 0.5), Duration::from_millis(500));
    for failed in [10, 40, u32::MAX] {
        assert!(backoff(failed, 60_000, 0.999) <= Duration::from_millis(60_000));
    }
    assert!(backoff(1, 100, 0.999) <= Duration::from_millis(100));
}
