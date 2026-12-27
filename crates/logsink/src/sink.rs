//! What a queue's writer thread writes to: one whole line at a time, and the
//! two things a plain `Write` cannot say - reopen (a file renamed by an
//! external rotation) and a notice of its own (a rotation that was refused).
//!
//! A sink is only ever used from its queue's thread (F22LG3: one queue and
//! one thread per sink, so a stuck file never starves standard output), which
//! is why `Send` is all it needs.

use std::io::{self, Write};

/// The destination of one queue.
pub trait Sink: Send {
    /// Writes one whole line (its newline included). A file rotates here, in
    /// the writer thread, never in the caller.
    fn write_line(&mut self, line: &[u8]) -> io::Result<()>;

    /// Pushes what is buffered out; called after every line.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Opens the destination again: what `SIGUSR1` and `logrotate`'s
    /// `postrotate` ask after renaming the file. A sink without a file does
    /// nothing.
    fn reopen(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Something the sink has to say in the log itself (a rotation refused, a
    /// write that failed), at most once a minute; taken after every line.
    fn take_notice(&mut self) -> Option<String> {
        None
    }
}

/// Any `Write` as a sink: standard output, standard error, a test's buffer.
#[derive(Debug)]
pub struct Plain<W>(pub W);

impl<W: Write + Send> Sink for Plain<W> {
    fn write_line(&mut self, line: &[u8]) -> io::Result<()> {
        self.0.write_all(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_sink_writes_what_it_is_given_and_has_nothing_to_reopen_or_say() {
        let mut sink = Plain(Vec::new());
        sink.write_line(b"one\n").unwrap();
        sink.flush().unwrap();
        sink.reopen().unwrap();
        assert!(sink.take_notice().is_none());
        assert_eq!(sink.0, b"one\n");
    }
}
