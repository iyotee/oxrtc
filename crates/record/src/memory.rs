//! The sink of the tests: segments kept in memory, within bounds, with a
//! switch that makes it fail and a delay that makes it slow.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use oxrtc_core::BoxFuture;

use crate::section::RecordSettings;
use crate::sink::{Part, SegmentEnd, SegmentSink, SegmentStart, SinkError, SinkFactory};

/// Most segments kept.
pub const MAX_SEGMENTS: usize = 256;
/// Most bytes kept.
pub const MAX_BYTES: usize = 256 * 1024 * 1024;

/// One segment as a sink was told it.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The stream.
    pub stream: String,
    /// How it began.
    pub start: SegmentStart,
    /// Its parts.
    pub parts: Vec<Part>,
    /// How it ended; `None` while it is open, and when it was abandoned.
    pub end: Option<SegmentEnd>,
    /// It was given up.
    pub abandoned: bool,
}

impl Recorded {
    /// The segment as a file would hold it: the init segment and the parts.
    pub fn file(&self) -> Vec<u8> {
        let mut file = self.start.init.to_vec();
        for part in &self.parts {
            file.extend_from_slice(&part.bytes);
        }
        file
    }
}

#[derive(Debug, Default)]
struct Store {
    segments: Mutex<Vec<Recorded>>,
    failing: AtomicBool,
    /// What each write of a part takes.
    delay: Mutex<Duration>,
}

impl Store {
    fn lock(&self) -> MutexGuard<'_, Vec<Recorded>> {
        self.segments.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check(&self) -> Result<(), SinkError> {
        if self.failing.load(Ordering::SeqCst) { Err(SinkError("the disk failed".to_owned())) } else { Ok(()) }
    }
}

/// The segments of every recorder it made a sink for.
#[derive(Debug, Clone, Default)]
pub struct Memory(Arc<Store>);

impl Memory {
    /// The segments so far, in the order they were opened.
    pub fn segments(&self) -> Vec<Recorded> {
        self.0.lock().clone()
    }

    /// Makes every call fail from now on, or work again.
    pub fn fail(&self, failing: bool) {
        self.0.failing.store(failing, Ordering::SeqCst);
    }

    /// Makes each write of a part take `delay`, as a disk that cannot keep up.
    pub fn delay(&self, delay: Duration) {
        *self.0.delay.lock().unwrap_or_else(PoisonError::into_inner) = delay;
    }
}

impl SinkFactory for Memory {
    fn sink(&self, stream: &str, _settings: &RecordSettings) -> Box<dyn SegmentSink> {
        Box::new(MemorySink { store: self.0.clone(), stream: stream.to_owned(), open: None })
    }
}

struct MemorySink {
    store: Arc<Store>,
    stream: String,
    /// Where its open segment is in the store.
    open: Option<usize>,
}

impl MemorySink {
    fn open_now(&mut self, start: &SegmentStart) -> Result<(), SinkError> {
        self.store.check()?;
        let mut segments = self.store.lock();
        if segments.len() >= MAX_SEGMENTS {
            return Err(SinkError("too many segments in memory".to_owned()));
        }
        self.open = Some(segments.len());
        segments.push(Recorded {
            stream: self.stream.clone(),
            start: start.clone(),
            parts: Vec::new(),
            end: None,
            abandoned: false,
        });
        Ok(())
    }

    fn change(&mut self, change: impl FnOnce(&mut Recorded)) -> Result<(), SinkError> {
        self.store.check()?;
        let mut segments = self.store.lock();
        let segment = self.open.and_then(|at| segments.get_mut(at));
        change(segment.ok_or_else(|| SinkError("no segment open".to_owned()))?);
        Ok(())
    }
}

impl SegmentSink for MemorySink {
    fn open<'a>(&'a mut self, start: &'a SegmentStart) -> BoxFuture<'a, Result<(), SinkError>> {
        let done = self.open_now(start);
        Box::pin(std::future::ready(done))
    }

    fn write(&mut self, part: Part) -> BoxFuture<'_, Result<(), SinkError>> {
        let held: usize = self.store.lock().iter().flat_map(|s| &s.parts).map(|p| p.bytes.len()).sum();
        let done = if held.saturating_add(part.bytes.len()) > MAX_BYTES {
            Err(SinkError("too many bytes in memory".to_owned()))
        } else {
            self.change(|segment| segment.parts.push(part))
        };
        let delay = *self.store.delay.lock().unwrap_or_else(PoisonError::into_inner);
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            done
        })
    }

    fn close(&mut self, end: SegmentEnd) -> BoxFuture<'_, Result<(), SinkError>> {
        let done = self.change(|segment| segment.end = Some(end));
        self.open = None;
        Box::pin(std::future::ready(done))
    }

    fn abandon(&mut self) -> BoxFuture<'_, ()> {
        if let Some(at) = self.open.take()
            && let Some(segment) = self.store.lock().get_mut(at)
        {
            segment.abandoned = true;
        }
        Box::pin(std::future::ready(()))
    }
}
