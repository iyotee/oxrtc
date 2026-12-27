//! The harness of the `ingest_query` fuzz target (F14 TSOUT3): the query of
//! `POST /api/stream.ts` and `POST /api/stream`, and what the first bytes of a
//! body make of the format. The target's input is a query string, a NUL, and
//! the head of a body.

use axum::http::Uri;
use oxrtc_core::{PublishRefusal, validate_publish_name};
use oxrtc_rawfmt::{MAX_SNIFF, Sniff, sniff};

use crate::routes::Query;

/// Each way a registry may refuse a sender, as the route answers it: always a
/// 4xx or a 503, never a success, and a stream that is not there is go2rtc's words.
fn told() -> Result<(), String> {
    let all = [
        PublishRefusal::Disabled,
        PublishRefusal::NeedCredentials,
        PublishRefusal::BadCredentials,
        PublishRefusal::Forbidden,
        PublishRefusal::BadName(oxrtc_core::NameRefusal::Invalid),
        PublishRefusal::NoSuchStream,
        PublishRefusal::AlreadyPublishing,
        PublishRefusal::TooManyPublishers,
        PublishRefusal::TooManyFromAddress,
        PublishRefusal::TooManyStreams,
        PublishRefusal::TooManySources,
        PublishRefusal::Unavailable,
    ];
    for refusal in &all {
        let status = crate::ingest::refused(refusal).status();
        if !(status.is_client_error() || status.as_u16() == 503) {
            return Err(format!("{refusal:?} is told as {status}"));
        }
    }
    Ok(())
}

/// A query string and a body head (split at the first NUL): the `dst` the
/// route reads is refused as a stream name or is one a recorder could write as
/// a file name, the sniffer's verdict is stable and stays inside the head, and
/// nothing panics.
pub fn ingest_query(data: &[u8]) -> Result<(), String> {
    told()?;
    let (query, body) = match data.iter().position(|b| *b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    if let Ok(text) = std::str::from_utf8(query)
        && let Ok(uri) = format!("/api/stream.ts?{text}").parse::<Uri>()
        && let Ok(query) = Query::of(&uri)
    {
        let name = query.first("dst").unwrap_or_default();
        if validate_publish_name(name).is_ok() {
            let plain = !name.is_empty()
                && name.len() <= 128
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
                && !name.starts_with('.');
            if !plain {
                return Err(format!("{name:?} accepted as a stream name to publish under"));
            }
        }
    }
    let head = body.get(..body.len().min(MAX_SNIFF)).unwrap_or_default();
    match sniff(head) {
        Sniff::Is(_, skip) if skip > head.len() => Err(format!("skip {skip} of a head of {}", head.len())),
        Sniff::NeedMore(wanted) if wanted <= head.len() || wanted > MAX_SNIFF => {
            Err(format!("needs {wanted} bytes of a head of {}", head.len()))
        }
        verdict => {
            if sniff(head) == verdict {
                Ok(())
            } else {
                Err("two sniffs of one head differ".to_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_harness_accepts_what_the_routes_accept_and_nothing_trips_it() {
        let mut ts = vec![0x47, 0x40, 0x00, 0x10];
        ts.resize(188, 0xFF);
        let mut ts_body = ts.clone();
        ts_body.extend_from_slice(&ts);
        for case in [
            b"dst=cam".to_vec(),
            b"dst=cam\0\x00\x00\x00\x01\x67".to_vec(),
            [b"dst=cam\0".to_vec(), ts_body].concat(),
            b"dst=..%2Fx".to_vec(),
            b"dst=%00".to_vec(),
            b"dst=_publish".to_vec(),
            b"dst=a%20b&dst=c\0FLV".to_vec(),
            b"".to_vec(),
            b"&&&===\0\xFF\xFF".to_vec(),
        ] {
            assert_eq!(ingest_query(&case), Ok(()), "{case:?}");
        }
    }
}
