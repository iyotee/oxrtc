//! What WHEP's HTTP exchange says, read without I/O: how an answer's status
//! becomes a [`PeerError`] class, what an answer must carry, where its
//! `Location` may point, and the SDP text of a trickled candidate (RFC 8840's
//! `application/trickle-ice-sdpfrag`).
//!
//! No message here repeats a body, a header value or a query: a bearer token
//! and a TURN password travel in those.

use oxrtc_core::PeerError;
use oxrtc_rest::RestError;
use url::Url;

/// What the server's `POST` answer holds that the session needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The SDP answer.
    pub sdp: String,
    /// The session resource, `None` when the server names none (go2rtc).
    pub location: Option<String>,
    /// The resource's entity tag, which a trickle `PATCH` must repeat.
    pub etag: Option<String>,
}

/// How a status that is not a success reads, as every pulled source's errors
/// are classed (the `PeerError` doc: 401 and 403 are an authentication
/// refusal, 404 and 410 no such stream, 429 and 503 a server that rations).
pub fn refusal(status: u16, doing: &str) -> PeerError {
    match status {
        401 | 403 => PeerError::Auth,
        404 | 410 => PeerError::Declined(format!("{doing}: no such stream ({status})")),
        429 | 503 => PeerError::Busy(format!("{doing}: the server answered {status}")),
        400..=499 => PeerError::Declined(format!("{doing}: the server answered {status}")),
        500..=599 => PeerError::Unreachable(format!("{doing}: the server answered {status}")),
        _ => PeerError::Protocol(format!("{doing}: the server answered {status}, which a WHEP server does not")),
    }
}

/// A failure of the HTTP exchange itself, classed the same way.
pub fn transport(error: RestError, doing: &str) -> PeerError {
    match error {
        RestError::Unreachable(why) => PeerError::Unreachable(format!("{doing}: {why}")),
        RestError::Timeout(secs) => PeerError::Unreachable(format!("{doing}: no answer within {secs}s")),
        RestError::Busy => PeerError::Busy(format!("{doing}: too many requests of this source at once")),
        RestError::TooLarge { limit } => {
            PeerError::Protocol(format!("{doing}: the answer is larger than {limit} bytes"))
        }
        RestError::TooManyRedirects => PeerError::Protocol(format!("{doing}: too many redirects")),
        RestError::RedirectRefused(why) => PeerError::Protocol(format!(
            "{doing}: a redirect to {why} is not followed (#redirect=any follows another host, never to cleartext from TLS)"
        )),
        RestError::BadRedirect => PeerError::Protocol(format!("{doing}: a redirect to something that is not HTTP(S)")),
        RestError::Decode(_) | RestError::Invalid(_) => PeerError::Protocol(format!("{doing}: the request is invalid")),
    }
}

/// Whether `Access-Control-Allow-Methods` lists `PATCH`: the server takes
/// trickled candidates (MediaMTX reads the same header).
pub fn allows_patch(allow_methods: &str) -> bool {
    allow_methods.split(',').any(|method| method.trim().eq_ignore_ascii_case("PATCH"))
}

/// The media type of a `Content-Type`, parameters dropped.
fn media_type(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or_default().trim()
}

/// Whether text is an SDP, by its first line (`v=0`).
pub fn looks_like_sdp(body: &[u8]) -> bool {
    body.starts_with(b"v=0")
}

/// Reads the answer to the offer's `POST`: `201` with `application/sdp`
/// (MediaMTX demands both). More tolerant than that where go2rtc's server
/// needs it: a `200` is taken, and so is an answer with no `Content-Type`
/// when the body is an SDP, which `COMPATIBILITY.md` says.
pub fn answer_of(
    status: u16,
    content_type: Option<&str>,
    location: Option<&str>,
    etag: Option<&str>,
    body: &[u8],
    resource_base: &str,
) -> Result<Answer, PeerError> {
    match status {
        200 | 201 => {}
        other => return Err(refusal(other, "the offer")),
    }
    let typed = content_type.map(media_type);
    let sdp_type = typed.is_some_and(|t| t.eq_ignore_ascii_case("application/sdp"));
    if !sdp_type && !(typed.is_none_or(str::is_empty) && looks_like_sdp(body)) {
        return Err(PeerError::Protocol(
            "the answer to the offer is not application/sdp (the Content-Type is wrong or missing)".to_owned(),
        ));
    }
    let sdp = String::from_utf8(body.to_vec())
        .map_err(|_| PeerError::Protocol("the answer to the offer is not UTF-8 text".to_owned()))?;
    let location = location.filter(|l| !l.trim().is_empty()).map(|l| resolve_location(resource_base, l)).transpose()?;
    Ok(Answer { sdp, location, etag: etag.map(str::trim).filter(|e| !e.is_empty()).map(str::to_owned) })
}

/// Where `location` points, resolved against the address that answered, and
/// required to stay on that authority (scheme, host and port): a server that
/// sends this process to another address is making it send the bearer token
/// and the session's `DELETE` there, which is a request forgery, not a WHEP
/// session (MediaMTX and go2rtc follow it). A refusal names no address.
pub fn resolve_location(base: &str, location: &str) -> Result<String, PeerError> {
    let refused = |why: &str| PeerError::Protocol(format!("the Location of the session {why}"));
    let base = Url::parse(base).map_err(|_| refused("cannot be resolved"))?;
    let next = base.join(location.trim()).map_err(|_| refused("is not an address"))?;
    if (base.scheme(), base.host_str(), base.port_or_known_default())
        != (next.scheme(), next.host_str(), next.port_or_known_default())
    {
        return Err(refused("names another authority than the one that answered, and is not followed"));
    }
    if !next.username().is_empty() || next.password().is_some() {
        return Err(refused("carries a credential"));
    }
    Ok(next.into())
}

/// `sdp`'s first media section: its `m=` line, its `a=mid`, and the ICE
/// credentials in force there (the section's own, else the session's).
struct Section<'a> {
    m_line: &'a str,
    mid: &'a str,
    ufrag: &'a str,
    pwd: &'a str,
}

fn first_section(sdp: &str) -> Option<Section<'_>> {
    let (mut m_line, mut mid, mut ufrag, mut pwd) = (None, None, None, None);
    let (mut session_ufrag, mut session_pwd) = (None, None);
    for line in sdp.lines() {
        let line = line.trim_end();
        if line.starts_with("m=") {
            if m_line.is_some() {
                break;
            }
            m_line = Some(line.trim_start_matches("m="));
        } else if let Some(value) = line.strip_prefix("a=mid:") {
            mid = mid.or(m_line.map(|_| value));
        } else if let Some(value) = line.strip_prefix("a=ice-ufrag:") {
            if m_line.is_some() { ufrag = Some(value) } else { session_ufrag = Some(value) }
        } else if let Some(value) = line.strip_prefix("a=ice-pwd:") {
            if m_line.is_some() { pwd = Some(value) } else { session_pwd = Some(value) }
        }
    }
    Some(Section {
        m_line: m_line?,
        mid: mid.unwrap_or("0"),
        ufrag: ufrag.or(session_ufrag)?,
        pwd: pwd.or(session_pwd)?,
    })
}

/// The `mid` and the ICE user fragment of `sdp`'s first media section, which
/// a signalling that sends candidates as JSON (Amazon Kinesis') names them
/// by. `None` when the SDP has no media section or no ICE credentials.
pub fn first_mid_and_ufrag(sdp: &str) -> Option<(String, String)> {
    first_section(sdp).map(|section| (section.mid.to_owned(), section.ufrag.to_owned()))
}

/// The candidate `line` (no leading `a=`) as the body of a `PATCH`, written as
/// MediaMTX writes it: the offer's first media line, its `mid`, the ICE
/// credentials and the candidate. `None` when the offer has no media section
/// or no credentials to name the session by.
pub fn trickle_fragment(offer: &str, line: &str) -> Option<String> {
    let section = first_section(offer)?;
    if line.contains(['\r', '\n']) {
        return None;
    }
    Some(format!(
        "m={}\r\na=mid:{}\r\na=ice-ufrag:{}\r\na=ice-pwd:{}\r\na={}\r\n",
        section.m_line, section.mid, section.ufrag, section.pwd, line
    ))
}

/// `sdp` with the candidate `lines` it does not hold yet added to its first
/// media section and `a=end-of-candidates` after them: the complete offer of
/// a peer that does not trickle (go2rtc's server needs every candidate in it).
pub fn with_candidates(sdp: &str, lines: &[String]) -> String {
    let fresh: Vec<&String> = lines.iter().filter(|l| !sdp.contains(l.as_str()) && !l.contains(['\r', '\n'])).collect();
    if fresh.is_empty() {
        return sdp.to_owned();
    }
    let mut out = String::with_capacity(sdp.len() + fresh.iter().map(|l| l.len() + 4).sum::<usize>() + 24);
    let (mut in_first, mut done) = (false, false);
    let add = |out: &mut String| {
        for line in &fresh {
            out.push_str(&format!("a={line}\r\n"));
        }
        out.push_str("a=end-of-candidates\r\n");
    };
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            if in_first && !done {
                add(&mut out);
                done = true;
            }
            in_first = !done;
        }
        out.push_str(line);
        if in_first && !line.ends_with('\n') {
            out.push_str("\r\n");
        }
    }
    if in_first && !done {
        add(&mut out);
    }
    out
}

#[cfg(test)]
#[path = "whep_wire_tests.rs"]
mod tests;
