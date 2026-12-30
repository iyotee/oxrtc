//! The body of an HTTP ingest as bytes the pump reads (F14 TSOUT3): the
//! request's chunks, at the pace the sender writes them, under a ceiling in
//! bytes a second and a deadline on a sender that goes quiet.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::BodyDataStream;
use bytes::{Buf, Bytes};
use futures_util::Stream;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::time::{Instant, Sleep};

/// How long a sender may write nothing before its ingest ends.
pub(crate) const IDLE: Duration = Duration::from_secs(15);

/// The most a sender that was quiet may write at once: what the ceiling allows
/// in this long. Credit for silence longer than that is not kept, so that a
/// camera that wrote a few megabits for an hour cannot then flood for minutes.
const CREDIT: Duration = Duration::from_secs(1);

/// The chunks of a request body as an `AsyncRead`, written at most `rate`
/// bytes a second (with [`CREDIT`] of slack) and ended after [`IDLE`] without a
/// byte.
///
/// A sender above the rate is slowed, not cut: the next read is not polled
/// until the bytes already taken are due, so the socket's window fills and the
/// sender's own writes block, as they do against any slow reader.
pub(crate) struct Paced<S> {
    chunks: S,
    chunk: Bytes,
    rate: u64,
    /// When the bytes taken so far are due at the ceiling.
    paid_until: Instant,
    /// The next read waits for this, when the sender is ahead of the ceiling.
    due: Option<Pin<Box<Sleep>>>,
    idle: Pin<Box<Sleep>>,
    idle_after: Duration,
}

impl<S> Paced<S> {
    /// `chunks` read at `rate` bytes a second at most (at least 1), ended
    /// after `idle_after` of silence.
    pub(crate) fn new(chunks: S, rate: u64, idle_after: Duration) -> Self {
        let now = Instant::now();
        Self {
            chunks,
            chunk: Bytes::new(),
            rate: rate.max(1),
            paid_until: now,
            due: None,
            idle: Box::pin(tokio::time::sleep_until(now + idle_after)),
            idle_after,
        }
    }

    /// Accounts for `n` bytes taken at `now`: when they are due.
    fn pay(&mut self, n: usize, now: Instant) -> Instant {
        if let Some(floor) = now.checked_sub(CREDIT) {
            self.paid_until = self.paid_until.max(floor);
        }
        self.paid_until += Duration::from_nanos((n as u64).saturating_mul(1_000_000_000) / self.rate);
        self.paid_until
    }
}

/// The body of an axum request.
pub(crate) type Body = Paced<BodyDataStream>;

impl<S> AsyncRead for Paced<S>
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(due) = this.due.as_mut() {
            if due.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            this.due = None;
        }
        while this.chunk.is_empty() {
            match Pin::new(&mut this.chunks).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => this.chunk = chunk,
                Poll::Ready(Some(Err(error))) => {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionAborted, error.to_string())));
                }
                // The body ended: a read of no bytes.
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => {
                    return if this.idle.as_mut().poll(cx).is_ready() {
                        Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "the sender wrote nothing")))
                    } else {
                        Poll::Pending
                    };
                }
            }
        }
        let n = this.chunk.len().min(buf.remaining());
        buf.put_slice(this.chunk.get(..n).unwrap_or_default());
        this.chunk.advance(n);
        let now = Instant::now();
        let due = this.pay(n, now);
        this.idle.as_mut().reset(due.max(now) + this.idle_after);
        if due > now {
            this.due = Some(Box::pin(tokio::time::sleep_until(due)));
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use tokio::io::AsyncReadExt;

    type Item = Result<Bytes, axum::Error>;

    fn chunks(sizes: &[usize]) -> impl Stream<Item = Item> + Unpin + use<> {
        stream::iter(sizes.iter().map(|n| Ok(Bytes::from(vec![7u8; *n]))).collect::<Vec<Item>>())
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_above_the_ceiling_is_slowed_to_it() {
        // 4 chunks of 1000 bytes at 1000 bytes a second: the last is due at 3 s.
        let mut input = Paced::new(chunks(&[1000, 1000, 1000, 1000]), 1000, IDLE);
        let started = Instant::now();
        let mut all = Vec::new();
        input.read_to_end(&mut all).await.unwrap();
        assert_eq!(all.len(), 4000);
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(4) && took < Duration::from_secs(5), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_sender_banks_no_more_than_a_second_of_credit() {
        // One chunk, ten seconds of silence, then 5000 bytes at once, at 1000
        // bytes a second: one second of them passes, the rest is paced.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Item>(8);
        let chunks = Box::pin(stream::poll_fn(move |cx| rx.poll_recv(cx)));
        let mut input = Paced::new(chunks, 1000, IDLE);
        let started = Instant::now();
        let sender = tokio::spawn(async move {
            tx.send(Ok(Bytes::from(vec![7u8; 100]))).await.unwrap();
            tokio::time::sleep(Duration::from_secs(10)).await;
            for _ in 0..5 {
                tx.send(Ok(Bytes::from(vec![7u8; 1000]))).await.unwrap();
            }
        });
        let mut all = Vec::new();
        input.read_to_end(&mut all).await.unwrap();
        sender.await.unwrap();
        assert_eq!(all.len(), 5100);
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(14) && took < Duration::from_secs(15), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_under_the_ceiling_is_not_delayed() {
        let mut input = Paced::new(chunks(&[100, 100]), 1_000_000, IDLE);
        let started = Instant::now();
        let mut all = Vec::new();
        input.read_to_end(&mut all).await.unwrap();
        assert_eq!(all.len(), 200);
        assert!(started.elapsed() < Duration::from_millis(10));
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_that_goes_quiet_ends_after_the_idle_time() {
        let (_keep, quiet) = futures_channel_pair();
        let mut input = Paced::new(quiet, 1_000_000, Duration::from_secs(15));
        let started = Instant::now();
        let mut byte = [0u8; 1];
        let error = input.read(&mut byte).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), Duration::from_secs(15));
    }

    #[tokio::test]
    async fn a_failed_body_is_an_error_not_an_end() {
        let broken = stream::iter(vec![Ok(Bytes::from_static(b"ab")), Err(axum::Error::new("reset"))]);
        let mut input = Paced::new(broken, 1_000_000, IDLE);
        let mut all = Vec::new();
        let error = input.read_to_end(&mut all).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(all, b"ab");
    }

    /// A stream that never yields, and the value that keeps it open.
    fn futures_channel_pair() -> (tokio::sync::mpsc::Sender<()>, impl Stream<Item = Item> + Unpin) {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
        let pending = stream::poll_fn(move |cx| match rx.poll_recv(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(_) => Poll::Pending,
        });
        (tx, Box::pin(pending))
    }
}
