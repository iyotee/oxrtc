//! The sink that writes segment files, fragmented MP4 or MPEG-TS:
//! [`FileSinks`] makes one [`FileSink`] for each recorder.
//!
//! A segment is one file. Its name is the record path template's at the wall
//! time of the segment's first sample, ending `.mp4` or `.ts`. A fragmented
//! MP4 file is the init segment with `udta/mtxi` in its `moov`, then each part;
//! an MPEG-TS file is its parts alone, the first starting with the program
//! tables. Each part is written as it is closed, so a crash loses at most the
//! part in memory. The file is made when its first part is
//! written, never at `open`: a segment that held nothing leaves nothing, and
//! the first thing on the disk is a file a reader can play. When an MP4 segment
//! is complete the duration the `mvhd` said 0 for is written in it; a transport
//! stream has no header to patch.
//!
//! Nothing here blocks the runtime: each call is one task of a blocking pool
//! bounded to [`io_threads`] across all the recorders. A recorder reads
//! nothing while its call runs, so a disk that cannot keep up costs the
//! recorder its queue's budget and then frames (a hole, counted), never
//! memory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use oxrtc_core::BoxFuture;
use oxrtc_mp4::read::patch_mvhd_duration;
use oxrtc_recstore::{Container, Mtxi, PathTemplate, TimeZone};
use tokio::sync::Semaphore;

use crate::events::{Events, RecordEvent};
use crate::section::{Format, Fsync, RecordSettings};
use crate::sink::{Part, SegmentEnd, SegmentSink, SegmentStart, SinkError, SinkFactory};
use crate::splice::with_mtxi;

/// Names tried for one segment before giving up: the name of a segment is
/// taken only by a file that this recorder or another made at the same
/// instant.
const MAX_CLASHES: u32 = 64;

/// The threads of the blocking pool: as many as there are processors, up to
/// four. Writing a part is a system call, not work, and a disk does not go
/// faster with more of them.
pub fn io_threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 4)
}

/// Whether `text` is a usable `record.path`, said with what is wrong with it.
/// The configuration checks it at load, so that a template that cannot name a
/// segment is refused before anything records.
pub fn check_path(text: &str) -> Result<(), String> {
    PathTemplate::parse(text, Container::Fmp4).map(drop).map_err(|e| e.to_string())
}

/// What is to be said once when recording by `text`, if anything: a name that
/// two times can share.
pub fn path_warning(text: &str) -> Option<&'static str> {
    PathTemplate::parse(text, Container::Fmp4).ok().and_then(|template| template.warning())
}

/// Makes the sinks that write files.
#[derive(Debug, Clone)]
pub struct FileSinks {
    pool: Arc<Semaphore>,
    events: Events,
    zone: TimeZone,
}

impl FileSinks {
    /// Sinks that announce on `events` and name files in `zone`'s local time
    /// (what `%Y` to `%S` say; `%z` and `%s` name the instant either way).
    pub fn new(events: Events, zone: TimeZone) -> Self {
        Self::with_io_threads(events, zone, io_threads())
    }

    /// As [`Self::new`], with `threads` calls at once at most (1 at least).
    pub fn with_io_threads(events: Events, zone: TimeZone, threads: usize) -> Self {
        Self { pool: Arc::new(Semaphore::new(threads.max(1))), events, zone }
    }

    /// The events every sink made here announces on.
    pub fn events(&self) -> &Events {
        &self.events
    }
}

impl SinkFactory for FileSinks {
    fn sink(&self, stream: &str, settings: &RecordSettings) -> Box<dyn SegmentSink> {
        let container = match settings.format {
            Format::Fmp4 => Container::Fmp4,
            Format::MpegTs => Container::MpegTs,
        };
        let template = PathTemplate::parse(&settings.path, container).map_err(|e| format!("record.path: {e}"));
        Box::new(FileSink {
            stream: stream.to_owned(),
            template,
            format: settings.format,
            fsync: settings.fsync,
            zone: self.zone.clone(),
            pool: self.pool.clone(),
            events: self.events.clone(),
            current: None,
        })
    }
}

/// The segment being written.
struct Current {
    /// `ftyp` and `moov` with `mtxi`: the head of the file. Empty for MPEG-TS.
    init: Bytes,
    /// The wall time of the first sample.
    wall: SystemTime,
    /// The file, once its first part is written.
    file: Option<Written>,
}

struct Written {
    file: File,
    path: PathBuf,
    /// Bytes in it: the init segment and the parts.
    bytes: u64,
    /// How far its latest part reaches from the start of the segment.
    end: Duration,
    /// When its latest part was written: what its modification time is set
    /// back to once the header is patched.
    modified: SystemTime,
}

/// One recorder's segments, as files.
pub struct FileSink {
    stream: String,
    template: Result<PathTemplate, String>,
    format: Format,
    fsync: Fsync,
    zone: TimeZone,
    pool: Arc<Semaphore>,
    events: Events,
    current: Option<Current>,
}

impl FileSink {
    /// Runs `work` on the blocking pool, waiting for a place in it.
    async fn blocking<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T, SinkError> {
        let _place = self.pool.acquire().await.map_err(|_| SinkError("the writer pool is closed".to_owned()))?;
        tokio::task::spawn_blocking(work).await.map_err(|why| SinkError(format!("the writer thread failed: {why}")))
    }

    fn template(&self) -> Result<PathTemplate, SinkError> {
        self.template.clone().map_err(SinkError)
    }

    async fn write_part(&mut self, part: Part) -> Result<(), SinkError> {
        let mut current = self.current.take().ok_or_else(|| SinkError("a part with no segment open".to_owned()))?;
        let (stream, fsync, zone) = (self.stream.clone(), self.fsync, self.zone.clone());
        let template = self.template()?;
        let (current, created, result) = self
            .blocking(move || {
                let (created, result) = put(&mut current, &part, &template, &stream, &zone, fsync);
                (current, created, result)
            })
            .await?;
        let failed = result.err().map(|e| SinkError(format!("{}: {e}", describe(&current))));
        self.current = Some(current);
        if let Some(path) = created {
            self.events.send(RecordEvent::SegmentCreated { stream: self.stream.clone(), path });
        }
        failed.map_or(Ok(()), Err)
    }
}

/// Where the segment is, for an error.
fn describe(current: &Current) -> String {
    current.file.as_ref().map_or_else(|| "creating the segment".to_owned(), |w| w.path.display().to_string())
}

impl SegmentSink for FileSink {
    fn open<'a>(&'a mut self, start: &'a SegmentStart) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(async move {
            self.template()?;
            let nanos = |at: Duration| i64::try_from(at.as_nanos()).unwrap_or(i64::MAX);
            let wall = start.wall.duration_since(UNIX_EPOCH).map_or(0, nanos);
            let mtxi =
                Mtxi { stream_id: start.run, segment_number: start.number, dts_ns: nanos(start.start), wall_ns: wall };
            let init = match self.format {
                Format::Fmp4 => with_mtxi(&start.init, &mtxi).map(Bytes::from).ok_or_else(|| {
                    SinkError("the init segment has no moov to put the segment's number in".to_owned())
                })?,
                // A transport stream has no place for the segment's number.
                Format::MpegTs => start.init.clone(),
            };
            // A segment still open here was never closed: its file is left as
            // it is (the recovery of the next start reads it).
            self.current = Some(Current { init, wall: start.wall, file: None });
            Ok(())
        })
    }

    fn write(&mut self, part: Part) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(self.write_part(part))
    }

    fn close(&mut self, end: SegmentEnd) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(async move {
            let Some(mut current) = self.current.take() else { return Ok(()) };
            let fsync = self.fsync;
            let (current, result) = self
                .blocking(move || {
                    let result = finish(&mut current, Some(end.duration), fsync);
                    (current, result)
                })
                .await?;
            // Whatever happened, no more is written to this segment.
            let Some(written) = current.file else { return Ok(()) };
            match result {
                Ok(bytes) => {
                    let (stream, path, duration) = (self.stream.clone(), written.path, end.duration);
                    self.events.send(RecordEvent::SegmentComplete { stream, path, duration, bytes });
                    Ok(())
                }
                Err(e) => Err(SinkError(format!("closing {}: {e}", written.path.display()))),
            }
        })
    }

    fn abandon(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let Some(mut current) = self.current.take() else { return };
            let fsync = self.fsync;
            // What was written stays, with the duration of the parts that made
            // it into the file, so that a reader can tell where it ends.
            let end = current.file.as_ref().map(|w| w.end);
            let _ = self.blocking(move || finish(&mut current, end, fsync)).await;
        })
    }
}

/// Writes `part` into the segment, making its file first when it is the first.
/// The path of the file when this call made it (even if a write then failed:
/// the file is on the disk), and how the writing went.
fn put(
    current: &mut Current,
    part: &Part,
    template: &PathTemplate,
    stream: &str,
    zone: &TimeZone,
    fsync: Fsync,
) -> (Option<PathBuf>, io::Result<()>) {
    let mut created = None;
    if current.file.is_none() {
        let (file, path) = match create(template, stream, zone, current.wall) {
            Ok(made) => made,
            Err(e) => return (None, Err(e)),
        };
        let mut written =
            Written { file, path: path.clone(), bytes: 0, end: Duration::ZERO, modified: SystemTime::now() };
        if let Err(e) = written.file.write_all(&current.init) {
            // Not a file anyone could read: it does not stay.
            drop(written);
            let _ = fs::remove_file(&path);
            return (None, Err(e));
        }
        written.bytes = current.init.len() as u64;
        current.file = Some(written);
        created = Some(path);
    }
    let Some(written) = current.file.as_mut() else { return (created, Ok(())) };
    let result = written
        .file
        .write_all(&part.bytes)
        .and_then(|()| if fsync == Fsync::Part { written.file.sync_data() } else { Ok(()) });
    if result.is_ok() {
        written.bytes += part.bytes.len() as u64;
        written.end = part.end;
        written.modified = SystemTime::now();
    }
    (created, result)
}

/// Completes the file: the duration into the header, the modification time
/// back to the last part's, the file on the disk as `fsync` asks. The size.
fn finish(current: &mut Current, duration: Option<Duration>, fsync: Fsync) -> io::Result<u64> {
    let Some(written) = current.file.as_mut() else { return Ok(0) };
    if let Some(duration) = duration.filter(|_| !current.init.is_empty()) {
        let mut head = current.init.to_vec();
        let millis = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        // A duration the header cannot hold (more than 49 days in
        // milliseconds) leaves it 0: readers compute it from the parts.
        if patch_mvhd_duration(&mut head, millis) {
            written.file.seek(SeekFrom::Start(0))?;
            written.file.write_all(&head)?;
        }
    }
    if fsync != Fsync::None {
        written.file.sync_all()?;
    }
    // The header write moved it to now; the file's own time is its last part's.
    let _ = written.file.set_modified(written.modified);
    Ok(written.bytes)
}

/// Makes the segment's file: the first name the template gives from `wall`
/// that no file has. MediaMTX overwrites a file of the same name; a recorder
/// that did so would destroy a recording on a clock set back, or on a restart
/// within the second of a template with no `%f`.
fn create(template: &PathTemplate, stream: &str, zone: &TimeZone, wall: SystemTime) -> io::Result<(File, PathBuf)> {
    let step = template.resolution();
    let mut named = wall;
    for _ in 0..MAX_CLASHES {
        let path = template
            .encode(stream, named, zone)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a segment path has no directory"))?;
        fs::create_dir_all(parent)?;
        stays_under(template.root(), parent)?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => named += step,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "every name tried for the segment is taken"))
}

/// Refuses a directory that is not under the root once links are followed: a
/// stream's directory made a link to somewhere else would take the recording
/// there. The root itself may be a link (an operator's choice); what is made
/// below it may not lead out.
fn stays_under(root: &Path, directory: &Path) -> io::Result<()> {
    let (root, directory) = (fs::canonicalize(root)?, fs::canonicalize(directory)?);
    if directory.starts_with(&root) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} leads out of the recording root {}", directory.display(), root.display()),
        ))
    }
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
