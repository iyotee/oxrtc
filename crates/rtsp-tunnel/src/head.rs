//! The HTTP/1 head that opens a tunnel: a request on the server's side, a
//! response on the client's.
//!
//! [`parse_head`] works on whatever has been read so far: `None` means "read
//! more", and the bytes after the head are left to the caller (they are already
//! the tunnel's: frames, base64 or RTSP). The head is bounded
//! ([`MAX_HEAD_BYTES`], [`MAX_HEAD_LINES`]), so the caller's buffer is too: a
//! longer one is refused before it is complete.
//!
//! A request is read strictly (CRLF, no folded line, no space before the colon):
//! a server must not read a head differently from whatever stands in front of
//! it. A response may end its lines with a bare LF, which go2rtc's HTTP client
//! accepts from cameras too.

/// The most bytes of a head, its empty line included.
pub const MAX_HEAD_BYTES: usize = 8 * 1024;

/// The most header lines of a head, the start line not counted.
pub const MAX_HEAD_LINES: usize = 32;

/// Why a head is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HeadError {
    /// Over [`MAX_HEAD_BYTES`] bytes.
    #[error("the HTTP head is longer than {MAX_HEAD_BYTES} bytes")]
    TooLong,
    /// Over [`MAX_HEAD_LINES`] header lines.
    #[error("the HTTP head has more than {MAX_HEAD_LINES} header lines")]
    TooManyLines,
    /// The first line is neither an HTTP/1 request line nor a status line.
    #[error("not an HTTP/1 start line")]
    StartLine,
    /// A header line is not `name: value`.
    #[error("a malformed HTTP header line")]
    HeaderLine,
    /// A control character, or bytes that are not UTF-8.
    #[error("a control character in the HTTP head")]
    Control,
}

/// The first line of a head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// `GET /path HTTP/1.1`.
    Request {
        /// The method, as sent.
        method: String,
        /// The request target, as sent.
        target: String,
        /// `true` for HTTP/1.0.
        http_1_0: bool,
    },
    /// `HTTP/1.1 200 OK`.
    Response {
        /// The status code.
        status: u16,
        /// `true` for HTTP/1.0.
        http_1_0: bool,
    },
}

/// A complete head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// Its first line.
    pub start: Start,
    headers: Vec<(String, String)>,
}

impl Head {
    /// The first value of a header, its name compared without case.
    pub fn header<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all(name).next()
    }

    /// Every value of a header, in order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter(move |(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The comma-separated tokens of every line of a header.
    pub fn tokens<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.all(name).flat_map(|v| v.split(',')).map(str::trim).filter(|t| !t.is_empty())
    }

    /// Whether a header lists a token, compared without case.
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.tokens(name).any(|t| t.eq_ignore_ascii_case(token))
    }
}

/// Which head is expected: it sets how strictly line ends are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// A request, read by a server.
    Request,
    /// A response, read by a client.
    Response,
}

/// The head at the start of `bytes`, and its length: `None` while it is not
/// complete.
///
/// # Errors
///
/// [`HeadError`] for a head that is too long or too big, or that is not
/// HTTP/1: the connection is then to be closed.
pub fn parse_head(bytes: &[u8], expect: Expect) -> Result<Option<(Head, usize)>, HeadError> {
    let window = bytes.get(..MAX_HEAD_BYTES).unwrap_or(bytes);
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut at = 0;
    loop {
        let rest = window.get(at..).unwrap_or_default();
        let Some(end) = rest.iter().position(|&b| b == b'\n') else {
            return if bytes.len() >= MAX_HEAD_BYTES { Err(HeadError::TooLong) } else { Ok(None) };
        };
        let mut line = rest.get(..end).unwrap_or_default();
        match line.strip_suffix(b"\r") {
            Some(stripped) => line = stripped,
            None if expect == Expect::Request => return Err(HeadError::HeaderLine),
            None => {}
        }
        at += end + 1;
        if line.is_empty() {
            break;
        }
        if lines.len() > MAX_HEAD_LINES {
            return Err(HeadError::TooManyLines);
        }
        lines.push(line);
    }
    let mut lines = lines.into_iter();
    let start = start_line(text(lines.next().ok_or(HeadError::StartLine)?)?, expect)?;
    let mut headers = Vec::new();
    for line in lines {
        let line = text(line)?;
        let (name, value) = line.split_once(':').ok_or(HeadError::HeaderLine)?;
        if name.is_empty() || !name.bytes().all(is_token) {
            return Err(HeadError::HeaderLine);
        }
        headers.push((name.to_owned(), value.trim_matches([' ', '\t']).to_owned()));
    }
    Ok(Some((Head { start, headers }, at)))
}

/// A line as text: no control character but the tab.
fn text(line: &[u8]) -> Result<&str, HeadError> {
    if line.iter().any(|&b| b == 0x7F || (b < 0x20 && b != b'\t')) {
        return Err(HeadError::Control);
    }
    std::str::from_utf8(line).map_err(|_| HeadError::Control)
}

/// A header name's characters (RFC 9110 section 5.6.2).
fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn version(text: &str) -> Result<bool, HeadError> {
    match text {
        "HTTP/1.1" => Ok(false),
        "HTTP/1.0" => Ok(true),
        _ => Err(HeadError::StartLine),
    }
}

fn start_line(line: &str, expect: Expect) -> Result<Start, HeadError> {
    let mut parts = line.splitn(3, ' ');
    let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
        return Err(HeadError::StartLine);
    };
    match expect {
        Expect::Request => {
            let last = parts.next().ok_or(HeadError::StartLine)?;
            if first.is_empty() || !first.bytes().all(is_token) || second.is_empty() || second.contains('\t') {
                return Err(HeadError::StartLine);
            }
            Ok(Start::Request { method: first.to_owned(), target: second.to_owned(), http_1_0: version(last)? })
        }
        Expect::Response => {
            let http_1_0 = version(first)?;
            if second.len() != 3 || !second.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HeadError::StartLine);
            }
            let status = second.parse().map_err(|_| HeadError::StartLine)?;
            Ok(Start::Response { status, http_1_0 })
        }
    }
}

/// A value safe to write into a head: no line break, no other control
/// character. A caller's URL or credential never adds a header of its own.
pub(crate) fn writable(value: &str) -> bool {
    !value.bytes().any(|b| b == 0x7F || (b < 0x20 && b != b'\t'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Result<Option<(Head, usize)>, HeadError> {
        parse_head(text.as_bytes(), Expect::Request)
    }

    #[test]
    fn a_head_is_read_once_complete_and_the_rest_is_left() {
        let bytes = b"GET /cam HTTP/1.1\r\nHost: a\r\nX-Sessioncookie:  abc \r\n\r\nT1BU";
        let end = bytes.len() - 4;
        for cut in 0..end {
            assert_eq!(parse_head(&bytes[..cut], Expect::Request), Ok(None), "cut at {cut}");
        }
        let (head, used) = parse_head(bytes, Expect::Request).unwrap().unwrap();
        assert_eq!(used, end);
        assert_eq!(head.start, Start::Request { method: "GET".into(), target: "/cam".into(), http_1_0: false });
        assert_eq!(head.header("x-sessioncookie"), Some("abc"));
        assert_eq!(head.header("host"), Some("a"));
        assert_eq!(head.header("origin"), None);
    }

    #[test]
    fn tokens_are_split_over_commas_and_lines() {
        let (head, _) =
            request("GET / HTTP/1.1\r\nConnection: keep-alive, Upgrade\r\nconnection: x\r\n\r\n").unwrap().unwrap();
        assert!(head.has_token("Connection", "upgrade"));
        assert_eq!(head.tokens("connection").collect::<Vec<_>>(), ["keep-alive", "Upgrade", "x"]);
    }

    #[test]
    fn a_response_may_end_its_lines_with_a_bare_lf_and_a_request_may_not() {
        let (head, used) = parse_head(b"HTTP/1.0 200 OK\nA: b\n\nRTSP", Expect::Response).unwrap().unwrap();
        assert_eq!(head.start, Start::Response { status: 200, http_1_0: true });
        assert_eq!(used, 22);
        assert_eq!(request("GET / HTTP/1.1\nHost: a\n\n"), Err(HeadError::HeaderLine));
    }

    #[test]
    fn what_is_not_http_1_is_refused() {
        for text in [
            "OPTIONS rtsp://a RTSP/1.0\r\n\r\n",
            "GET /a\r\n\r\n",
            "GET  /a HTTP/1.1\r\n\r\n",
            "G(T /a HTTP/1.1\r\n\r\n",
            "\r\n",
        ] {
            assert_eq!(request(text), Err(HeadError::StartLine), "{text:?}");
        }
        for text in ["HTTP/2 200 OK\r\n\r\n", "HTTP/1.1 20 OK\r\n\r\n", "HTTP/1.1 +20 OK\r\n\r\n"] {
            assert_eq!(parse_head(text.as_bytes(), Expect::Response), Err(HeadError::StartLine), "{text:?}");
        }
    }

    #[test]
    fn folded_lines_and_spaces_before_the_colon_are_refused() {
        assert_eq!(request("GET / HTTP/1.1\r\nA: b\r\n c\r\n\r\n"), Err(HeadError::HeaderLine));
        assert_eq!(request("GET / HTTP/1.1\r\nA : b\r\n\r\n"), Err(HeadError::HeaderLine));
        assert_eq!(request("GET / HTTP/1.1\r\nA: b\rc\r\n\r\n"), Err(HeadError::Control));
        assert_eq!(request("GET / HTTP/1.1\r\nA: b\0\r\n\r\n"), Err(HeadError::Control));
    }

    #[test]
    fn the_length_bound_is_hit_before_the_head_is_complete() {
        let long = format!("GET / HTTP/1.1\r\nA: {}", "b".repeat(MAX_HEAD_BYTES));
        assert_eq!(request(&long), Err(HeadError::TooLong));
        // Complete, but over the bound.
        assert_eq!(request(&format!("{long}\r\n\r\n")), Err(HeadError::TooLong));
        assert_eq!(request(&long[..MAX_HEAD_BYTES - 1]), Ok(None));
    }

    #[test]
    fn the_line_bound_counts_header_lines() {
        let lines = |n: usize| format!("GET / HTTP/1.1\r\n{}\r\n", "A: b\r\n".repeat(n));
        assert!(request(&lines(MAX_HEAD_LINES)).unwrap().is_some());
        assert_eq!(request(&lines(MAX_HEAD_LINES + 1)), Err(HeadError::TooManyLines));
    }
}
