//! The harnesses of the fuzz targets `ws_frames`, `http_tunnel_head` and
//! `base64_stream` (`fuzz/`), run under proptest too. Each returns the broken
//! invariant by name.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::base64_stream::Base64Stream;
use crate::decoder::{Control, Decoder, Side};
use crate::frame::{MAX_FRAME, write_data};
use crate::head::{Expect, MAX_HEAD_BYTES, parse_head};
use crate::{quicktime, websocket};

/// What a decoder gave for a whole input.
#[derive(Debug, PartialEq, Eq)]
struct Read {
    data: Vec<u8>,
    controls: Vec<Control>,
    error: Option<crate::decoder::WsError>,
}

/// Reads sizes drawn from the first bytes, so that the cuts are the input's.
fn sizes(seed: &[u8]) -> impl FnMut() -> usize {
    let mut at = 0;
    move || {
        at += 1;
        seed.get(at % seed.len().max(1)).map_or(1, |&b| usize::from(b % 17) + 1)
    }
}

fn chunks<'a>(mut bytes: &'a [u8], seed: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    let mut size = sizes(seed);
    std::iter::from_fn(move || {
        let take = size().min(bytes.len());
        let (chunk, rest) = bytes.split_at_checked(take)?;
        bytes = rest;
        (!chunk.is_empty()).then_some(chunk)
    })
}

fn decode<'a>(side: Side, parts: impl Iterator<Item = &'a [u8]>) -> Result<Read, String> {
    let mut decoder = Decoder::new(side);
    let mut read = Read { data: Vec::new(), controls: Vec::new(), error: None };
    let mut fed = 0;
    for part in parts {
        fed += part.len();
        let result = decoder.decode(part, &mut read.data, &mut read.controls);
        if decoder.held() > 14 + 125 {
            return Err(format!("the decoder holds {} bytes", decoder.held()));
        }
        if read.data.len() > fed {
            return Err("more payload than input".into());
        }
        if let Err(error) = result {
            read.error = Some(error);
            break;
        }
    }
    Ok(read)
}

/// Any bytes into the frame decoder, whole and cut: the same data, controls and
/// error, bounded memory; then the input written as frames, read back as it was.
pub fn frames(input: &[u8]) -> Result<(), String> {
    for side in [Side::Server, Side::Client] {
        let whole = decode(side, std::iter::once(input))?;
        let cut = decode(side, chunks(input, input))?;
        if whole != cut {
            return Err(format!("{side:?}: cut reads give something else than one read"));
        }
        let key = (side == Side::Server).then_some([1, 2, 3, 4]);
        let mut wire = Vec::new();
        write_data(&mut wire, input, || key);
        let back = decode(side, chunks(&wire, input))?;
        if back.error.is_some() || back.data != input {
            return Err(format!("{side:?}: what was written is not what is read"));
        }
        if wire.len() > input.len() + (input.len() / MAX_FRAME + 1) * 14 {
            return Err("the framing costs more than a header per frame".into());
        }
    }
    Ok(())
}

/// Any bytes as the head of a request and of a response: the same verdict on
/// every prefix long enough, never a head longer than the bound; and what the
/// upgrade and the tunnel readers make of it.
pub fn head(input: &[u8]) -> Result<(), String> {
    for expect in [Expect::Request, Expect::Response] {
        let whole = parse_head(input, expect);
        let mut seen = 0;
        for part in chunks(input, input) {
            seen += part.len();
            match parse_head(input.get(..seen).unwrap_or(input), expect) {
                Ok(None) if seen >= MAX_HEAD_BYTES => return Err("a head over the bound is still awaited".into()),
                Ok(None) => {}
                verdict => {
                    if verdict != whole {
                        return Err("a longer read changes the verdict".into());
                    }
                    break;
                }
            }
        }
        let Ok(Some((head, used))) = whole else { continue };
        if used > MAX_HEAD_BYTES || used > input.len() {
            return Err(format!("a head of {used} bytes"));
        }
        if let Ok(upgrade) = websocket::read_upgrade(&head) {
            let answer = websocket::response(&upgrade);
            if !matches!(parse_head(&answer, Expect::Response), Ok(Some(_))) {
                return Err("our 101 is not a head".into());
            }
        }
        let _ = websocket::check_response(&head, "key");
        let _ = quicktime::check_response(&head);
        if let Ok(request) = quicktime::read_request(&head) {
            if request.cookie.is_empty() || request.cookie.len() > quicktime::MAX_COOKIE {
                return Err("a cookie out of bounds".into());
            }
            let client = quicktime::ClientTunnel {
                host: "h",
                target: &request.target,
                cookie: &request.cookie,
                authorization: None,
                user_agent: "o",
            };
            // A tab in the target is refused when written; all else reads back.
            if let Ok(bytes) = client.request(request.half) {
                let again = parse_head(&bytes, Expect::Request).ok().flatten();
                let again = again.and_then(|(head, _)| quicktime::read_request(&head).ok());
                if bytes.len() <= MAX_HEAD_BYTES && again.map(|a| a.cookie) != Some(request.cookie) {
                    return Err("the request written for a cookie does not carry it".into());
                }
            }
        }
    }
    Ok(())
}

fn unbase64<'a>(parts: impl Iterator<Item = &'a [u8]>) -> Result<(Vec<u8>, bool), String> {
    let mut stream = Base64Stream::new();
    let (mut out, mut fed) = (Vec::new(), 0);
    for part in parts {
        fed += part.len();
        let result = stream.decode(part, &mut out);
        if stream.held() > 3 || out.len() > fed / 4 * 3 + 3 {
            return Err("the base64 decoder grows beyond its input".into());
        }
        if result.is_err() {
            return Ok((out, false));
        }
    }
    Ok((out, true))
}

/// Any bytes into the base64 decoder, chunked and whole: the same; then the
/// input encoded in pieces, as two clients write it, read back as it was.
pub fn base64_body(input: &[u8]) -> Result<(), String> {
    if unbase64(std::iter::once(input))? != unbase64(chunks(input, input))? {
        return Err("chunked decoding differs from whole decoding".into());
    }
    let body: Vec<u8> = chunks(input, input).flat_map(|part| STANDARD.encode(part).into_bytes()).collect();
    if unbase64(chunks(&body, input))? != (input.to_vec(), true) {
        return Err("requests encoded one by one do not come back".into());
    }
    Ok(())
}
