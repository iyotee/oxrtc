//! A sound read from FFmpeg's standard output.

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::BoxFuture;
use tokio::io::AsyncReadExt;
use tokio::process::ChildStdout;
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinHandle;

use crate::play::PlayError;
use crate::play_loop::PcmSource;
use crate::process::{Process, Tail, drain};

/// The most read at once.
const CHUNK: usize = 16 * 1024;

/// How long the error output of an ended process is still read.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// How long a process that closed its output is given to exit.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// How long a killed process is given to be reaped.
const REAP: Duration = Duration::from_secs(1);

/// A running FFmpeg whose standard output is the sound.
pub(crate) struct ProcessSource {
    process: Process,
    stdout: Option<ChildStdout>,
    tail: Tail,
    errors: Option<JoinHandle<()>>,
    // Held while the process lives: the cap counts it.
    _permit: OwnedSemaphorePermit,
}

impl ProcessSource {
    /// Takes over a started FFmpeg (stdout piped, stderr piped).
    pub(crate) fn new(mut process: Process, permit: OwnedSemaphorePermit, label: String) -> Self {
        let stdout = process.child.stdout.take();
        let tail = Tail::default();
        let errors = process.child.stderr.take().map(|stderr| {
            let tail = tail.clone();
            tokio::spawn(async move { drain(stderr, tail, &label).await })
        });
        Self { process, stdout, tail, errors, _permit: permit }
    }

    fn why(&self) -> String {
        self.tail.joined().unwrap_or_else(|| "no error output".into())
    }
}

impl PcmSource for ProcessSource {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Bytes>, PlayError>> {
        Box::pin(async move {
            let Some(stdout) = self.stdout.as_mut() else { return Ok(None) };
            let mut chunk = vec![0u8; CHUNK];
            let n = stdout.read(&mut chunk).await.map_err(|e| PlayError::Read(format!("ffmpeg output: {e}")))?;
            if n == 0 {
                return Ok(None);
            }
            chunk.truncate(n);
            Ok(Some(Bytes::from(chunk)))
        })
    }

    fn finish(&mut self) -> BoxFuture<'_, Result<(), PlayError>> {
        Box::pin(async move {
            let status = match tokio::time::timeout(EXIT_GRACE, self.process.child.wait()).await {
                Ok(status) => status.map_err(|e| PlayError::Failed(e.to_string()))?,
                Err(_) => {
                    self.process.kill();
                    return Err(PlayError::Failed(format!("it did not exit within {EXIT_GRACE:?} of its last sound")));
                }
            };
            if let Some(errors) = self.errors.take() {
                let _ = tokio::time::timeout(LAST_WORDS, errors).await;
            }
            if status.success() { Ok(()) } else { Err(PlayError::Failed(format!("{status}: {}", self.why()))) }
        })
    }

    fn abort(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.process.kill();
            let _ = tokio::time::timeout(REAP, self.process.child.wait()).await;
            if let Some(errors) = self.errors.take() {
                errors.abort();
            }
        })
    }
}
