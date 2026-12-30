//! A bounded, lossy queue from the caller to one writer thread.
//!
//! Log lines are produced on the runtime's worker threads (four on a
//! Raspberry Pi). Writing them to a sink directly blocks a worker whenever
//! the reader of that sink falls behind; openIVR records an unread 64 KiB
//! pipe wedging go2rtc within half an hour (D38). Here each line goes into a
//! bounded channel, which one thread of its own drains. A full queue drops
//! the line and counts it; the caller never blocks and never fails. Every
//! sink has a queue and a thread of its own (F22LG3), so a stuck file never
//! starves standard output, and a rotation or a reopen happens in that
//! thread, never in the caller.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::sink::Sink;

/// Lines held while the reader is slow: about 1 MiB of typical lines.
pub const DEFAULT_CAPACITY: usize = 4096;

/// How long a [`Flush`] waits for its sink to take what is queued before it
/// leaves the thread behind: a pipe nobody reads must not keep the process
/// from ending.
pub const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// How often a [`Flush`] looks at its thread while it waits.
const DRAIN_POLL: Duration = Duration::from_millis(2);

enum Message {
    Line(Vec<u8>),
    /// Wakes the thread to look at the reopen flag.
    Wake,
    Stop,
}

/// What the writer thread has to say in the log itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// This many lines were dropped (a full queue, or lines the sink refused).
    Dropped(u64),
    /// The sink's own words: a rotation refused, a reopen failed.
    Said(String),
}

/// What a formatter writes into; cheap to clone, never blocks.
#[derive(Clone)]
pub struct Writer {
    queue: SyncSender<Message>,
    dropped: Arc<AtomicU64>,
    reopen: Arc<AtomicBool>,
}

/// Writes out what is queued, then stops the thread, when dropped; a sink
/// that does not move is left after [`DRAIN_GRACE`].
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
/// `notice(n)` builds the line the thread writes for a [`Notice`] (the caller
/// has the time and the module table that line needs; this crate has neither);
/// a drop notice is written ahead of the next line.
pub fn spawn(
    sink: Box<dyn Sink>,
    capacity: usize,
    notice: impl Fn(Notice) -> Vec<u8> + Send + 'static,
) -> std::io::Result<(Writer, Flush)> {
    let (queue, lines) = sync_channel(capacity.max(1));
    let dropped = Arc::new(AtomicU64::new(0));
    let reopen = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new().name("oxrtc-log".into()).spawn({
        let dropped = dropped.clone();
        let reopen = reopen.clone();
        move || write_out(sink, &lines, &dropped, &reopen, notice)
    })?;
    Ok((Writer { queue: queue.clone(), dropped, reopen }, Flush { queue, thread: Some(thread) }))
}

fn write_out(
    mut sink: Box<dyn Sink>,
    lines: &Receiver<Message>,
    dropped: &AtomicU64,
    reopen: &AtomicBool,
    notice: impl Fn(Notice) -> Vec<u8>,
) {
    // Nowhere to report a failure to write the log but the log itself.
    let say = |sink: &mut Box<dyn Sink>, text: String| {
        let _ = sink.write_line(&notice(Notice::Said(text)));
        let _ = sink.flush();
    };
    while let Ok(message) = lines.recv() {
        if reopen.swap(false, Ordering::AcqRel)
            && let Err(error) = sink.reopen()
        {
            say(&mut sink, error.to_string());
        }
        let line = match message {
            Message::Line(line) => line,
            Message::Wake => continue,
            Message::Stop => break,
        };
        let lost = dropped.swap(0, Ordering::Relaxed);
        if lost > 0 && sink.write_line(&notice(Notice::Dropped(lost))).is_err() {
            dropped.fetch_add(lost, Ordering::Relaxed);
        }
        if sink.write_line(&line).is_err() {
            // The sink refused it (a full disk): lost, and counted.
            dropped.fetch_add(1, Ordering::Relaxed);
        }
        let _ = sink.flush();
        if let Some(text) = sink.take_notice() {
            say(&mut sink, text);
        }
    }
}

impl Writer {
    /// Lines lost since the last line written out.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Asks the thread to reopen its sink (a file that was renamed): before
    /// its next line, and at once if it is idle. Never blocks.
    pub fn reopen(&self) {
        self.reopen.store(true, Ordering::Release);
        // A full queue is a busy thread: it sees the flag at its next line.
        let _ = self.queue.try_send(Message::Wake);
    }
}

impl Writer {
    /// Queues one whole line, or drops and counts it if the queue is full.
    /// Never blocks, never fails.
    pub fn send(&self, line: &[u8]) {
        match self.queue.try_send(Message::Line(line.to_vec())) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

impl Write for Writer {
    /// The caller writes one whole line per call; see [`Writer::send`].
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.send(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Flush {
    fn drop(&mut self) {
        // What is queued (the last error before exit 1, say) must reach the
        // reader, so this waits - but not for ever: a stuck reader would
        // otherwise turn a stop request into a process that never ends.
        let Some(thread) = self.thread.take() else { return };
        let deadline = Instant::now() + DRAIN_GRACE;
        // A full queue makes room only if the sink moves.
        while matches!(self.queue.try_send(Message::Stop), Err(TrySendError::Full(_))) && Instant::now() < deadline {
            std::thread::sleep(DRAIN_POLL);
        }
        while !thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(DRAIN_POLL);
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Barrier, Mutex};

    use super::*;
    use crate::sink::Plain;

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

    fn notice(what: Notice) -> Vec<u8> {
        let lost = match what {
            Notice::Dropped(lost) => lost.to_string(),
            Notice::Said(text) => text,
        };
        format!("NOTICE {lost}\n").into_bytes()
    }

    #[test]
    fn a_slow_reader_loses_lines_but_never_blocks_the_caller() {
        let entered = Arc::new(Barrier::new(2));
        let gate = Arc::new(Barrier::new(2));
        let out = Arc::new(Mutex::new(Vec::new()));
        let sink = Stuck { entered: entered.clone(), gate: gate.clone(), opened: false, out: out.clone() };
        let (mut writer, flush) = spawn(Box::new(Plain(sink)), 4, notice).unwrap();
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
        let (writer, flush) = spawn(Box::new(Plain(sink)), 64, notice).unwrap();
        for n in 0..50 {
            let mut w = writer.clone();
            w.write_all(format!("{n}\n").as_bytes()).unwrap();
        }
        drop(flush);
        assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap().lines().count(), 50);
    }

    #[test]
    fn a_disconnected_queue_is_a_quiet_no_op() {
        let (mut writer, flush) = spawn(Box::new(Plain(std::io::sink())), 1, notice).unwrap();
        drop(flush);
        // The thread is gone; writing after it must not panic or block.
        writer.write_all(b"after the thread stopped\n").unwrap();
    }

    /// A sink that records what happens to it, and refuses lines on demand.
    struct Recorder {
        log: Arc<Mutex<Vec<String>>>,
        refuse: Arc<AtomicBool>,
        notice: Option<String>,
    }

    impl Sink for Recorder {
        fn write_line(&mut self, line: &[u8]) -> std::io::Result<()> {
            if self.refuse.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("disk full"));
            }
            self.log.lock().unwrap().push(String::from_utf8_lossy(line).trim_end().to_owned());
            Ok(())
        }
        fn reopen(&mut self) -> std::io::Result<()> {
            self.log.lock().unwrap().push("REOPEN".to_owned());
            Ok(())
        }
        fn take_notice(&mut self) -> Option<String> {
            self.notice.take()
        }
    }

    fn recorder() -> (Recorder, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let refuse = Arc::new(AtomicBool::new(false));
        (Recorder { log: log.clone(), refuse: refuse.clone(), notice: None }, log, refuse)
    }

    #[test]
    fn a_reopen_happens_in_the_thread_between_two_lines_and_at_once_when_idle() {
        let (sink, log, _) = recorder();
        let (mut writer, flush) = spawn(Box::new(sink), 8, notice).unwrap();
        writer.write_all(b"one\n").unwrap();
        writer.reopen();
        writer.write_all(b"two\n").unwrap();
        drop(flush);
        let seen = log.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.contains(&"REOPEN".to_owned()), "{seen:?}");
        assert!(
            seen.iter().position(|l| l == "REOPEN") < seen.iter().position(|l| l == "two"),
            "the reopen comes before the line queued after it: {seen:?}"
        );
    }

    #[test]
    fn lines_a_sink_refuses_are_counted_and_the_next_one_that_gets_through_says_so() {
        let (sink, log, refuse) = recorder();
        let (mut writer, flush) = spawn(Box::new(sink), 8, notice).unwrap();
        refuse.store(true, Ordering::Relaxed);
        writer.write_all(b"lost 1\n").unwrap();
        writer.write_all(b"lost 2\n").unwrap();
        while writer.dropped() < 2 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        refuse.store(false, Ordering::Relaxed);
        writer.write_all(b"back\n").unwrap();
        drop(flush);
        let seen = log.lock().unwrap().clone();
        assert_eq!(seen, ["NOTICE 2", "back"], "{seen:?}");
    }

    #[test]
    fn what_a_sink_has_to_say_is_written_after_the_line() {
        let (mut sink, log, _) = recorder();
        sink.notice = Some("cannot rotate".to_owned());
        let (mut writer, flush) = spawn(Box::new(sink), 8, notice).unwrap();
        writer.write_all(b"one\n").unwrap();
        drop(flush);
        assert_eq!(log.lock().unwrap().clone(), ["one", "NOTICE cannot rotate"]);
    }

    #[test]
    fn a_sink_that_never_moves_does_not_keep_the_flush_for_ever() {
        for capacity in [1, 8] {
            let (entered, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
            let stuck = Stuck { entered: entered.clone(), gate, opened: false, out: Arc::default() };
            let (writer, flush) = spawn(Box::new(Plain(stuck)), capacity, |_| Vec::new()).unwrap();
            writer.send(b"held\n");
            entered.wait();
            // One line waiting: the queue of one is full, the other is not.
            writer.send(b"waiting\n");
            let (done, ended) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                drop(flush);
                done.send(()).unwrap();
            });
            ended.recv_timeout(DRAIN_GRACE * 5).expect("the flush gives the thread up");
        }
    }
}
