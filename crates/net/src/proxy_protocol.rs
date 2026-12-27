//! The PROXY protocol (HAProxy, versions 1 and 2): the header a TCP proxy
//! writes first on a connection to say who the client is.
//!
//! RTSP is not HTTP: a proxy in front of it cannot add `X-Forwarded-For`, so
//! it tells the server the client's address in a header of its own, as
//! MediaMTX's `rtspTrustedProxies` expects. A server reads it only from the
//! peers it trusts ([`crate::TrustedProxies`]); from anyone else those bytes
//! are not a header, and the protocol on top refuses them.
//!
//! `parse` is the pure reader (a slice in, a verdict out, which the fuzz
//! target and its property test run); `read_header` takes exactly the bytes
//! of the header from a stream and not one more, so that what follows is the
//! protocol's own.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpStream;

/// Longest version 1 header, the line and its CR LF (the specification's).
pub const MAX_V1_BYTES: usize = 107;

/// Longest version 2 body this reads: addresses and TLVs. The addresses of a
/// TCP connection are 36 bytes; a proxy adds a few TLVs (the TLS facts, a
/// unique id), which are skipped.
pub const MAX_V2_BODY: usize = 512;

/// How long a trusted proxy has to send its header, in [`read_header`]'s
/// callers.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

const V2_SIGNATURE: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";
const V1_SIGNATURE: &[u8; 5] = b"PROXY";

/// What a header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    /// The proxy's own connection (a health check, `LOCAL`, `UNKNOWN`), or a
    /// transport this server has no address for: the peer stays the peer.
    Local,
    /// A connection from this client address.
    Proxied(SocketAddr),
}

/// Why a header is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyError {
    /// Not a header (what a peer that is no proxy sends first, a corrupted
    /// one, a version, a family or a length that does not exist).
    Malformed,
    /// A version 2 body longer than [`MAX_V2_BODY`].
    TooLong,
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => f.write_str("not a PROXY protocol header"),
            Self::TooLong => write!(f, "a PROXY protocol header longer than {MAX_V2_BODY} bytes"),
        }
    }
}

impl std::error::Error for ProxyError {}

/// What `parse` made of the bytes so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parsed {
    /// A header, `consumed` bytes long.
    Done {
        /// The header's length: the bytes after it are not its own.
        consumed: usize,
        /// What it says.
        header: Header,
    },
    /// A header so far: it needs `need` bytes in all to go on (at least one
    /// more than there are).
    Incomplete {
        /// The length to have before reading again.
        need: usize,
    },
}

/// Reads the header at the start of `buf`.
pub fn parse(buf: &[u8]) -> Result<Parsed, ProxyError> {
    let v1 = buf.iter().zip(V1_SIGNATURE).all(|(a, b)| a == b);
    let v2 = buf.iter().zip(V2_SIGNATURE).all(|(a, b)| *a == b);
    match (v1, v2) {
        (true, _) if buf.len() >= V1_SIGNATURE.len() => parse_v1(buf),
        (_, true) if buf.len() >= V2_SIGNATURE.len() => parse_v2(buf),
        (true, _) | (_, true) => Ok(Parsed::Incomplete { need: V1_SIGNATURE.len().max(buf.len() + 1) }),
        _ => Err(ProxyError::Malformed),
    }
}

fn parse_v1(buf: &[u8]) -> Result<Parsed, ProxyError> {
    let window = buf.get(..buf.len().min(MAX_V1_BYTES)).unwrap_or_default();
    let Some(end) = window.windows(2).position(|pair| pair == b"\r\n") else {
        return if buf.len() >= MAX_V1_BYTES {
            Err(ProxyError::Malformed)
        } else {
            Ok(Parsed::Incomplete { need: buf.len() + 1 })
        };
    };
    let line = window.get(..end).and_then(|l| std::str::from_utf8(l).ok()).ok_or(ProxyError::Malformed)?;
    let mut fields = line.split(' ');
    if fields.next() != Some("PROXY") {
        return Err(ProxyError::Malformed);
    }
    let header = match fields.next() {
        Some("UNKNOWN") => Header::Local,
        Some(family @ ("TCP4" | "TCP6")) => {
            let (Some(src), Some(dst), Some(src_port), Some(dst_port), None) =
                (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(ProxyError::Malformed);
            };
            let (src, _dst): (IpAddr, IpAddr) = if family == "TCP4" {
                (
                    src.parse::<Ipv4Addr>().map_err(|_| ProxyError::Malformed)?.into(),
                    dst.parse::<Ipv4Addr>().map_err(|_| ProxyError::Malformed)?.into(),
                )
            } else {
                (
                    src.parse::<Ipv6Addr>().map_err(|_| ProxyError::Malformed)?.into(),
                    dst.parse::<Ipv6Addr>().map_err(|_| ProxyError::Malformed)?.into(),
                )
            };
            let (src_port, _dst_port) = (port(src_port)?, port(dst_port)?);
            Header::Proxied(SocketAddr::new(src, src_port))
        }
        _ => return Err(ProxyError::Malformed),
    };
    Ok(Parsed::Done { consumed: end + 2, header })
}

/// A port as version 1 writes it: decimal, no sign, no more than 5 digits.
fn port(text: &str) -> Result<u16, ProxyError> {
    if text.is_empty() || text.len() > 5 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProxyError::Malformed);
    }
    text.parse().map_err(|_| ProxyError::Malformed)
}

fn parse_v2(buf: &[u8]) -> Result<Parsed, ProxyError> {
    let Some(fixed) = buf.get(..16) else { return Ok(Parsed::Incomplete { need: 16 }) };
    let (Some(&version_command), Some(&family_protocol)) = (fixed.get(12), fixed.get(13)) else {
        return Err(ProxyError::Malformed);
    };
    let length = usize::from(u16::from_be_bytes([*fixed.get(14).unwrap_or(&0), *fixed.get(15).unwrap_or(&0)]));
    if version_command >> 4 != 2 {
        return Err(ProxyError::Malformed);
    }
    if length > MAX_V2_BODY {
        return Err(ProxyError::TooLong);
    }
    let Some(body) = buf.get(16..16 + length) else { return Ok(Parsed::Incomplete { need: 16 + length }) };
    let consumed = 16 + length;
    let header = match version_command & 0x0f {
        0 => Header::Local,
        1 => match (family_protocol >> 4, family_protocol & 0x0f) {
            (1, 1) => {
                let src: [u8; 4] = body.get(..4).and_then(|b| b.try_into().ok()).ok_or(ProxyError::Malformed)?;
                let port: [u8; 2] = body.get(8..10).and_then(|b| b.try_into().ok()).ok_or(ProxyError::Malformed)?;
                Header::Proxied(SocketAddr::new(Ipv4Addr::from(src).into(), u16::from_be_bytes(port)))
            }
            (2, 1) => {
                let src: [u8; 16] = body.get(..16).and_then(|b| b.try_into().ok()).ok_or(ProxyError::Malformed)?;
                let port: [u8; 2] = body.get(32..34).and_then(|b| b.try_into().ok()).ok_or(ProxyError::Malformed)?;
                Header::Proxied(SocketAddr::new(Ipv6Addr::from(src).into(), u16::from_be_bytes(port)))
            }
            // Unspecified, a datagram transport, a Unix socket: no address to take.
            (0..=3, _) => Header::Local,
            _ => return Err(ProxyError::Malformed),
        },
        _ => return Err(ProxyError::Malformed),
    };
    Ok(Parsed::Done { consumed, header })
}

/// Why `read_header` failed.
#[derive(Debug)]
pub enum ReadError {
    /// The bytes are not a header.
    Refused(ProxyError),
    /// The stream ended or failed before the header was whole.
    Io(io::Error),
    /// No whole header within the time given.
    Timeout,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(f),
            Self::Io(error) => write!(f, "PROXY protocol header: {error}"),
            Self::Timeout => f.write_str("no PROXY protocol header in time"),
        }
    }
}

impl std::error::Error for ReadError {}

/// Whether the first bytes of a connection from a trusted peer begin a header:
/// `Some(true)` when they do, `Some(false)` when they cannot (the peer wrote
/// none, and what it wrote is its own protocol's), `None` while they are a
/// prefix of a signature and say neither yet.
pub fn begins_header(buf: &[u8]) -> Option<bool> {
    let v1 = buf.iter().zip(V1_SIGNATURE).all(|(a, b)| a == b);
    let v2 = buf.iter().zip(V2_SIGNATURE).all(|(a, b)| *a == b);
    if (v1 && buf.len() >= V1_SIGNATURE.len()) || (v2 && buf.len() >= V2_SIGNATURE.len()) {
        Some(true)
    } else if v1 || v2 {
        None
    } else {
        Some(false)
    }
}

/// How often a connection whose first bytes are a prefix of a signature is
/// looked at again.
const PEEK_PAUSE: Duration = Duration::from_millis(5);

/// Looks, without taking a byte, at whether a trusted peer begins with a
/// header. A peer that writes none is served as itself (MediaMTX 1.21.3's
/// `rtspTrustedProxies` does: a program on the proxy's own host keeps
/// working); one that writes nothing at all, or a part of a signature and then
/// nothing, is cut at `timeout`.
pub async fn peek_header(socket: &TcpStream, timeout: Duration) -> Result<bool, ReadError> {
    let look = async {
        let mut buf = [0u8; 12];
        loop {
            let n = socket.peek(&mut buf).await.map_err(ReadError::Io)?;
            if n == 0 {
                return Err(ReadError::Io(io::ErrorKind::UnexpectedEof.into()));
            }
            if let Some(begins) = begins_header(buf.get(..n).unwrap_or_default()) {
                return Ok(begins);
            }
            tokio::time::sleep(PEEK_PAUSE).await;
        }
    };
    tokio::time::timeout(timeout, look).await.map_err(|_| ReadError::Timeout)?
}

/// Reads the header a trusted proxy writes first, taking its bytes and no
/// other (what follows is the client's own), within `timeout`.
pub async fn read_header<R: AsyncRead + Unpin>(reader: &mut R, timeout: Duration) -> Result<Header, ReadError> {
    tokio::time::timeout(timeout, read_whole(reader)).await.map_err(|_| ReadError::Timeout)?
}

async fn read_whole<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Header, ReadError> {
    let mut buf: Vec<u8> = Vec::with_capacity(MAX_V1_BYTES);
    loop {
        match parse(&buf).map_err(ReadError::Refused)? {
            Parsed::Done { header, .. } => return Ok(header),
            Parsed::Incomplete { need } => {
                let at = buf.len();
                buf.resize(need.min(16 + MAX_V2_BODY), 0);
                let Some(more) = buf.get_mut(at..) else { return Err(ReadError::Refused(ProxyError::Malformed)) };
                reader.read_exact(more).await.map_err(ReadError::Io)?;
            }
        }
    }
}

/// A version 1 header for a connection from `client` to `server` (the proxy
/// in front of a test).
pub fn encode_v1(client: SocketAddr, server: SocketAddr) -> Vec<u8> {
    let family = if client.is_ipv4() && server.is_ipv4() { "TCP4" } else { "TCP6" };
    let (client_ip, server_ip) = match (client.ip(), server.ip()) {
        (IpAddr::V4(c), IpAddr::V4(s)) => (c.to_string(), s.to_string()),
        (c, s) => (as_v6(c).to_string(), as_v6(s).to_string()),
    };
    format!("PROXY {family} {client_ip} {server_ip} {} {}\r\n", client.port(), server.port()).into_bytes()
}

fn as_v6(ip: IpAddr) -> Ipv6Addr {
    match ip {
        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
        IpAddr::V6(v6) => v6,
    }
}

/// A version 2 header for a connection from `client` to `server`, with a TLV
/// of `tlv` bytes (a reader skips it) when asked.
pub fn encode_v2(client: SocketAddr, server: SocketAddr, tlv: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    let family = match (client.ip(), server.ip()) {
        (IpAddr::V4(c), IpAddr::V4(s)) => {
            body.extend_from_slice(&c.octets());
            body.extend_from_slice(&s.octets());
            0x11
        }
        (c, s) => {
            body.extend_from_slice(&as_v6(c).octets());
            body.extend_from_slice(&as_v6(s).octets());
            0x21
        }
    };
    body.extend_from_slice(&client.port().to_be_bytes());
    body.extend_from_slice(&server.port().to_be_bytes());
    body.extend_from_slice(tlv);
    let mut out = V2_SIGNATURE.to_vec();
    out.extend_from_slice(&[0x21, family]);
    out.extend_from_slice(&u16::try_from(body.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
#[path = "proxy_protocol_tests.rs"]
mod tests;
