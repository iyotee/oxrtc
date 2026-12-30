//! The log's writer: bounded, lossy, never blocking the caller.
//!
//! The queue itself is `oxrtc_logsink::queue` (its tests hold the drop
//! count and the flush); this file gives it the notice a drop leaves in the
//! log and the `MakeWriter` the console layer writes through. An unread
//! pipe wedged go2rtc within half an hour on openIVR's machine (D38): a
//! full queue drops the line and counts it, and the next line written says
//! how many were lost.

use std::io::Write;
use std::sync::Arc;

use oxrtc_logsink::format::unpainted;
use oxrtc_logsink::queue::{self, Notice};
use oxrtc_logsink::sink::Sink;
use tracing::Level;
use tracing_subscriber::fmt::MakeWriter;

use super::style::Style;

/// Lines held while the reader is slow: about 1 MiB of typical lines.
pub use queue::DEFAULT_CAPACITY as QUEUE_LINES;

/// What the formatter writes into; cheap to clone.
#[derive(Clone)]
pub struct LogWriter {
    queue: queue::Writer,
    /// Set for a sink that is not a terminal: the colour of the empty
    /// `log.format` is taken out of its lines.
    plain: Option<Arc<Style>>,
}

/// Writes out what is queued, then stops the thread, when dropped.
pub type LogFlush = queue::Flush;

/// The line a [`Notice`] is written as: a drop count ahead of the next line,
/// or what a sink has to say (a rotation it could not do).
fn notice(style: &Style, what: &Notice) -> Vec<u8> {
    let message = match what {
        Notice::Dropped(lost) => format!("{lost} log lines dropped: their reader did not keep up"),
        Notice::Said(text) => text.clone(),
    };
    let text = super::layer::render(style, crate::clock::instant(), Level::WARN, "oxrtc", &message, &[]);
    let mut line = text.into_bytes();
    line.push(b'\n');
    line
}

/// A writer to `sink` through a queue of `capacity` lines, and its flush;
/// the notice of a drop is written in the layout `style` names. `paints` is
/// whether the sink is a terminal that takes colour.
pub fn spawn(
    sink: Box<dyn Sink>,
    capacity: usize,
    style: Arc<Style>,
    paints: bool,
) -> std::io::Result<(LogWriter, LogFlush)> {
    let plain = (!paints).then(|| style.clone());
    let noticed = plain.clone();
    let (queue, flush) = queue::spawn(sink, capacity, move |what| {
        let line = notice(&style, &what);
        match &noticed {
            Some(style) if style.auto_colour() => unpainted(&line),
            _ => line,
        }
    })?;
    Ok((LogWriter { queue, plain }, flush))
}

impl LogWriter {
    /// Lines lost since the last line written out.
    pub fn dropped(&self) -> u64 {
        self.queue.dropped()
    }

    /// Queues one whole line; never blocks.
    pub fn send(&self, line: &[u8]) {
        match &self.plain {
            Some(style) if style.auto_colour() => self.queue.send(&unpainted(line)),
            _ => self.queue.send(line),
        }
    }

    /// Asks the sink's thread to open its file again.
    pub fn reopen(&self) {
        self.queue.reopen();
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.send(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.queue.flush()
    }
}

impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_drop_notice_is_a_log_line_of_the_binary() {
        let text = String::from_utf8(notice(&Style::default(), &Notice::Dropped(7))).unwrap();
        assert!(text.ends_with(" WRN [app] 7 log lines dropped: their reader did not keep up\n"), "{text}");
    }

    #[test]
    fn what_a_sink_says_is_a_warning_in_the_binarys_layout() {
        let text = String::from_utf8(notice(&Style::default(), &Notice::Said("cannot rotate x".into()))).unwrap();
        assert!(text.ends_with(" WRN [app] cannot rotate x\n"), "{text}");
    }

    #[test]
    fn a_line_written_reaches_the_sink_when_flushed() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let (mut writer, flush) =
            spawn(Box::new(oxrtc_logsink::sink::Plain(Shared(out.clone()))), 8, Arc::default(), false).unwrap();
        writer.write_all(b"one\n").unwrap();
        drop(flush);
        assert_eq!(out.lock().unwrap().as_slice(), b"one\n");
    }
}
