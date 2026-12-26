//! The hand-over between the socket and the pump: the datagrams a source takes
//! are queued, bounded in bytes, and read back as one byte stream (datagram
//! boundaries carry no meaning to a transport stream), several to a read so
//! that a busy stream costs one pass of the pump per 64 KiB, not per datagram.
//!
//! A full queue sheds the new datagram and says so; the socket's own buffer
//! is never the place a slow reader's backlog grows in.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use bytes::{Buf, Bytes};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc;

/// What the queue holds at most: 4 MiB, the default socket buffer, so that a
/// reader that stalls for as long as the socket could have held costs no more.
pub const MAX_QUEUED_BYTES: usize = 4 * 1024 * 1024;

/// The writing end.
#[derive(Debug)]
pub struct Producer {
    tx: mpsc::UnboundedSender<Bytes>,
    queued: Arc<AtomicUsize>,
    max: usize,
}

/// The reading end: the datagrams in the order they were queued, as one
/// stream that ends when the producer is dropped.
#[derive(Debug)]
pub struct DatagramReader {
    rx: mpsc::UnboundedReceiver<Bytes>,
    queued: Arc<AtomicUsize>,
    pending: Bytes,
}

/// A queue that holds at most `max` bytes.
pub fn queue(max: usize) -> (Producer, DatagramReader) {
    let (tx, rx) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    (Producer { tx, queued: queued.clone(), max }, DatagramReader { rx, queued, pending: Bytes::new() })
}

impl Producer {
    /// Queues a copy of `data`. `false` when the queue is full or the reader
    /// is gone: the datagram is not queued.
    pub fn push(&self, data: &[u8]) -> bool {
        let held = self.queued.fetch_add(data.len(), Ordering::AcqRel);
        if held.saturating_add(data.len()) > self.max || self.tx.send(Bytes::copy_from_slice(data)).is_err() {
            self.queued.fetch_sub(data.len(), Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Bytes queued and not yet read.
    #[cfg(any(test, feature = "fuzzing"))]
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }
}

impl AsyncRead for DatagramReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut wrote = false;
        while buf.remaining() > 0 {
            if self.pending.is_empty() {
                match self.rx.poll_recv(cx) {
                    Poll::Ready(Some(next)) => {
                        self.queued.fetch_sub(next.len(), Ordering::AcqRel);
                        self.pending = next;
                    }
                    // The producer is gone: what was read is the end of the stream.
                    Poll::Ready(None) => break,
                    Poll::Pending if wrote => break,
                    Poll::Pending => return Poll::Pending,
                }
            }
            let take = self.pending.len().min(buf.remaining());
            buf.put_slice(self.pending.get(..take).unwrap_or_default());
            self.pending.advance(take);
            wrote = true;
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
