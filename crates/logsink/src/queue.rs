//! A bounded, lossy queue from the caller to one writer thread.
//!
//! Log lines are produced on the runtime's worker threads (four on a
//! Raspberry Pi). Writing them to a sink directly blocks a worker whenever
//! the reader of that sink falls behind; openIVR records an unread 64 KiB
//! pipe wedging go2rtc within half an hour (D38). Here each line goes into a
//! bounded channel, which one thread of its own drains. A full queue drops
//! the line and counts it; the caller never blocks and never fails.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;

/// Lines held while the reader is slow: about 1 MiB of typical lines.
pub const DEFAULT_CAPACITY: usize = 4096;

enum Message {
    Line(Vec<u8>),
    Stop,
}

/// What a formatter writes into; cheap to clone, never blocks.
#[derive(Clone)]
pub struct Writer {
    queue: SyncSender<Message>,
    dropped: Arc<AtomicU64>,
}

/// Writes out what is queued, then stops the thread, when dropped.
pub struct Flush {
    queue: SyncSender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Flush {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Flush")
    }
}

/// A writer to `sink` through a queue of `capacity` lines, and its flush.
/// Before each line that follows a drop, `recovered(n)` builds the notice of
/// the `n` lines lost, written out ahead of it (the caller already has the
/// time and the module table that notice needs; this crate has neither).
pub fn spawn(
    sink: Box<dyn Write + Send>,
    capacity: usize,
    recovered: impl Fn(u64) -> Vec<u8> + Send + 'static,
) -> std::io::Result<(Writer, Flush)> {
    let (queue, lines) = sync_channel(capacity.max(1));
    let dropped = Arc::new(AtomicU64::new(0));
    let thread = std::thread::Builder::new().name("oxrtc-log".into()).spawn({
        let dropped = dropped.clone();
        move || write_out(sink, &lines, &dropped, recovered)
    })?;
    Ok((Writer { queue: queue.clone(), dropped }, Flush { queue, thread: Some(thread) }))
}

fn write_out(
    mut sink: Box<dyn Write + Send>,
    lines: &Receiver<Message>,
    dropped: &AtomicU64,
    recovered: impl Fn(u64) -> Vec<u8>,
) {
    while let Ok(Message::Line(line)) = lines.recv() {
        let lost = dropped.swap(0, Ordering::Relaxed);
        if lost > 0 {
            // Nowhere to report a failure to write the log.
            let _ = sink.write_all(&recovered(lost));
        }
        let _ = sink.write_all(&line);
        let _ = sink.flush();
    }
}

impl Writer {
    /// Lines lost since the last line written out.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Write for Writer {
    /// The caller writes one whole line per call; it is queued, or dropped
    /// and counted if the queue is full. Never blocks, never fails.
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.queue.try_send(Message::Line(buf.to_vec())) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Flush {
    fn drop(&mut self) {
        // Blocking here is fine: the process is ending, and what is queued
        // (the last error before exit 1, say) must reach the reader.
        let _ = self.queue.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier, Mutex};

    use super::*;

    /// A sink that holds its first write until the test lets it go.
    /// A sink whose first write says it has begun (`entered`), then waits
    /// for `gate`: the writer thread is then known to be holding a line.
    struct Stuck {
        entered: Arc<Barrier>,
        gate: Arc<Barrier>,
        opened: bool,
        out: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Stuck {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if !self.opened {
                self.entered.wait();
                self.gate.wait();
                self.opened = true;
            }
            self.out.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn notice(lost: u64) -> Vec<u8> {
        format!("NOTICE {lost}\n").into_bytes()
    }

    #[test]
    fn a_slow_reader_loses_lines_but_never_blocks_the_caller() {
        let entered = Arc::new(Barrier::new(2));
        let gate = Arc::new(Barrier::new(2));
        let out = Arc::new(Mutex::new(Vec::new()));
        let sink = Stuck { entered: entered.clone(), gate: gate.clone(), opened: false, out: out.clone() };
        let (mut writer, flush) = spawn(Box::new(sink), 4, notice).unwrap();
        writer.write_all(b"line 0\n").unwrap();
        // The writer thread now holds line 0, stuck in the sink: the queue's
        // four places are all there is. Waiting for that, not guessing it,
        // keeps the count exact.
        entered.wait();
        let started = std::time::Instant::now();
        for n in 1..20 {
            let mut w = writer.clone();
            w.write_all(format!("line {n}\n").as_bytes()).unwrap();
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "the caller waited on the reader");
        assert_eq!(writer.dropped(), 15, "19 lines, 4 places");
        gate.wait();
        // Until the thread makes room, a line is dropped like any other.
        loop {
            let before = writer.dropped();
            let mut w = writer.clone();
            w.write_all(b"after\n").unwrap();
            if writer.dropped() == before {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(flush);
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert!(text.contains("line 0\n"), "{text}");
        // The 15 lines lost while the sink was stuck, plus any "after" attempt
        // that found the queue still full before the thread made room.
        let reported: u64 = text.lines().find_map(|l| l.strip_prefix("NOTICE ")?.parse().ok()).unwrap_or(0);
        assert!(reported >= 15, "the drop count reaches the sink: {text}");
        assert!(text.ends_with("after\n"), "the flush writes what was queued: {text}");
    }

    #[test]
    fn the_flush_writes_every_queued_line() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let open = Arc::new(Barrier::new(1));
        let sink = Stuck { entered: open.clone(), gate: open, opened: false, out: out.clone() };
        let (writer, flush) = spawn(Box::new(sink), 64, notice).unwrap();
        for n in 0..50 {
            let mut w = writer.clone();
            w.write_all(format!("{n}\n").as_bytes()).unwrap();
        }
        drop(flush);
        assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap().lines().count(), 50);
    }

    #[test]
    fn a_disconnected_queue_is_a_quiet_no_op() {
        let (mut writer, flush) = spawn(Box::new(std::io::sink()), 1, notice).unwrap();
        drop(flush);
        // The thread is gone; writing after it must not panic or block.
        writer.write_all(b"after the thread stopped\n").unwrap();
    }
}
