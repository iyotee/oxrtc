//! Why a request failed. No variant repeats a header value, a body or a
//! full URL (its query may hold a vendor's token): callers that want the
//! host for a log line read it from the request they made, not from here.

use thiserror::Error;

/// Why [`crate::Client::send`](crate::RequestBuilder::send) did not give a
/// response.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RestError {
    /// The host could not be reached, or TLS or the HTTP handshake failed.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The response head or body is larger than the client's cap.
    #[error("the response is larger than {limit} bytes")]
    TooLarge {
        /// The cap it exceeded.
        limit: usize,
    },
    /// No response within the request's deadline.
    #[error("no answer within {0}s")]
    Timeout(u64),
    /// More redirects than the client follows, or a redirect back to an
    /// address already visited.
    #[error("too many redirects")]
    TooManyRedirects,
    /// A redirect to something that is not an HTTP(S) URL.
    #[error("a redirect to something that is not HTTP(S)")]
    BadRedirect,
    /// A redirect the client's [`crate::RedirectScope`] does not follow: to
    /// another host, or from `https` down to `http`.
    #[error("a redirect to {0} is not followed")]
    RedirectRefused(&'static str),
    /// Too many requests of this client are already in flight.
    #[error("too many requests in flight")]
    Busy,
    /// The body was not what the caller asked to decode it as.
    #[error("the response is not the expected shape: {0}")]
    Decode(String),
    /// The request could not be built (an invalid header value or URL).
    #[error("invalid request: {0}")]
    Invalid(String),
}
