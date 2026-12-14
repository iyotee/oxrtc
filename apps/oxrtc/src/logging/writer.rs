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

use oxrtc_logsink::queue;
use tracing::Level;
use tracing_subscriber::fmt::MakeWriter;

use super::style::Style;

/// Lines held while the reader is slow: about 1 MiB of typical lines.
pub use queue::DEFAULT_CAPACITY as QUEUE_LINES;

/// What the formatter writes into; cheap to clone.
#[derive(Clone)]
pub struct LogWriter(queue::Writer);

/// Writes out what is queued, then stops the thread, when dropped.
pub type LogFlush = queue::Flush;

/// The notice written ahead of the next line when `lost` lines were dropped.
fn notice(style: &Style, lost: u64) -> Vec<u8> {
    let text = super::layer::render(
        style,
        crate::clock::instant(),
        Level::WARN,
        "oxrtc",
        &format!("{lost} log lines dropped: their reader did not keep up"),
        &[],
    );
    let mut line = text.into_bytes();
    line.push(b'\n');
    line
}

/// A writer to `sink` through a queue of `capacity` lines, and its flush;
/// the notice of a drop is written in the layout `style` names.
pub fn spawn(
    sink: Box<dyn Write + Send>,
    capacity: usize,
    style: Arc<Style>,
) -> std::io::Result<(LogWriter, LogFlush)> {
    let (writer, flush) = queue::spawn(sink, capacity, move |lost| notice(&style, lost))?;
    Ok((LogWriter(writer), flush))
}

impl LogWriter {
    /// Lines lost since the last line written out.
    pub fn dropped(&self) -> u64 {
        self.0.dropped()
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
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
        let text = String::from_utf8(notice(&Style::default(), 7)).unwrap();
        assert!(text.ends_with(" WRN [app] 7 log lines dropped: their reader did not keep up\n"), "{text}");
    }

    #[test]
    fn a_line_written_reaches_the_sink_when_flushed() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let (mut writer, flush) = spawn(Box::new(Shared(out.clone())), 8, Arc::default()).unwrap();
        writer.write_all(b"one\n").unwrap();
        drop(flush);
        assert_eq!(out.lock().unwrap().as_slice(), b"one\n");
    }
}
