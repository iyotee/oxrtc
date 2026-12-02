//! What the first bytes of a connection to the HTTPS port say it is: TLS, or
//! a plain HTTP request sent there by mistake (an `http://` address typed
//! with the HTTPS port), which Go's servers - go2rtc's and MediaMTX's - answer
//! with a `400` that says so, where a bare TLS alert reads as a broken
//! connection.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// What a plain HTTP request on the HTTPS port is answered with: the words
/// Go's `net/http` uses.
pub(crate) const PLAIN_HTTP_ANSWER: &[u8] = b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\nContent-Length: 48\r\n\r\nClient sent an HTTP request to an HTTPS server.\n";

/// The request methods a plain request starts with, and the space after.
const METHODS: [&[u8]; 9] =
    [b"GET ", b"HEAD ", b"POST ", b"PUT ", b"DELETE ", b"OPTIONS ", b"PATCH ", b"CONNECT ", b"TRACE "];

/// The longest start [`classify`] reads.
pub(crate) const SNIFF_BYTES: usize = 8;

/// What the bytes read so far say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Too few bytes to tell: read more.
    More,
    /// A TLS record, or bytes that are neither: the handshake takes them (and
    /// answers what is not TLS with its own alert).
    Tls,
    /// A plain HTTP request's start.
    Http,
}

/// Tells the start of a TLS handshake from the start of an HTTP request.
pub(crate) fn classify(seen: &[u8]) -> Verdict {
    let Some(first) = seen.first() else {
        return Verdict::More;
    };
    // A TLS handshake record (22), or any byte no method starts with.
    if *first == 0x16 || !METHODS.iter().any(|m| m.first() == Some(first)) {
        return Verdict::Tls;
    }
    let mut more = false;
    for method in METHODS {
        if seen.starts_with(method) {
            return Verdict::Http;
        }
        if method.starts_with(seen) {
            more = true;
        }
    }
    if more && seen.len() < SNIFF_BYTES { Verdict::More } else { Verdict::Tls }
}

/// A stream that hands back the bytes already read from it before reading on:
/// what the sniff took is read again by the handshake.
pub(crate) struct Rewind<T> {
    prefix: Vec<u8>,
    pos: usize,
    inner: T,
}

impl<T> Rewind<T> {
    pub(crate) fn new(prefix: Vec<u8>, inner: T) -> Self {
        Self { prefix, pos: 0, inner }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Rewind<T> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(rest) = this.prefix.get(this.pos..).filter(|rest| !rest.is_empty()) {
            let n = rest.len().min(buf.remaining());
            buf.put_slice(rest.get(..n).unwrap_or_default());
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Rewind<T> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

#[cfg(test)]
#[path = "tls_sniff_tests.rs"]
mod tests;
