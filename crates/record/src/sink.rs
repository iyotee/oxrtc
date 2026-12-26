//! Where a recorder's segments go: the [`SegmentSink`] trait, what it is told
//! ([`SegmentStart`], [`Part`], [`SegmentEnd`]) and the sink that keeps
//! nothing ([`NoDisk`]).

use std::fmt;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::{BoxFuture, TrackInfo};
use thiserror::Error;

use crate::section::RecordSettings;

/// A segment begins.
#[derive(Debug, Clone)]
pub struct SegmentStart {
    /// The run it belongs to: one connection of the source with one track
    /// list. Segments of one run follow each other with nothing between.
    pub run: [u8; 16],
    /// Its number in the run, from 0.
    pub number: u64,
    /// The time of its first sample on the hub's timeline.
    pub start: Duration,
    /// The same as wall time: what the segment is named by.
    pub wall: SystemTime,
    /// `ftyp` and `moov`: what the parts are read with.
    pub init: Bytes,
    /// The tracks written, in the order of their ids.
    pub tracks: Vec<TrackInfo>,
    /// Each track's codec string.
    pub codecs: Vec<String>,
}

/// One `moof` and `mdat` of the open segment.
#[derive(Debug, Clone)]
pub struct Part {
    /// The bytes.
    pub bytes: Bytes,
    /// Its `mfhd` sequence number, from 1 in each segment.
    pub sequence: u32,
    /// Whether it starts on a keyframe.
    pub independent: bool,
    /// Where its latest sample ends, from the segment's start.
    pub end: Duration,
}

/// Why a segment ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// It reached `segment_seconds`; the next one of the same run follows.
    Rotation,
    /// The stream's tracks changed.
    Tracks,
    /// Frames were lost: the recorder fell behind its queue.
    Lost,
    /// The source sent nothing for a while.
    Idle,
    /// The subscription ended (the source failed, the stream was removed).
    SourceEnded,
    /// The recorder was stopped.
    Stopped,
}

impl EndReason {
    /// Its name in the log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rotation => "rotation",
            Self::Tracks => "tracks changed",
            Self::Lost => "frames lost",
            Self::Idle => "source silent",
            Self::SourceEnded => "source ended",
            Self::Stopped => "stopped",
        }
    }
}

/// The open segment is complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentEnd {
    /// How long it lasts.
    pub duration: Duration,
    /// Parts written.
    pub parts: u32,
    /// Bytes of its parts, the init segment not counted.
    pub bytes: u64,
    /// Why it ends.
    pub reason: EndReason,
}

/// A sink could not take what it was given.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct SinkError(pub String);

/// One recorder's output. It is called in order: `open`, `write` any number
/// of times, then `close`; or `abandon` after a failure. While a call has not
/// returned the recorder reads nothing: its queue's budget is what bounds the
/// memory a slow sink costs.
pub trait SegmentSink: Send {
    /// A segment begins.
    fn open<'a>(&'a mut self, start: &'a SegmentStart) -> BoxFuture<'a, Result<(), SinkError>>;
    /// A part of the open segment.
    fn write(&mut self, part: Part) -> BoxFuture<'_, Result<(), SinkError>>;
    /// The open segment is complete.
    fn close(&mut self, end: SegmentEnd) -> BoxFuture<'_, Result<(), SinkError>>;
    /// The open segment cannot be completed.
    fn abandon(&mut self) -> BoxFuture<'_, ()>;
}

/// Makes the sink of each recorder.
pub trait SinkFactory: Send + Sync + fmt::Debug {
    /// The sink of the recorder of `stream`.
    fn sink(&self, stream: &str, settings: &RecordSettings) -> Box<dyn SegmentSink>;
}

/// The sink that keeps nothing: the recorders run, cut parts and segments and
/// are listed, and no byte is stored. What the server uses until it writes
/// files (F19W2).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDisk;

impl SinkFactory for NoDisk {
    fn sink(&self, _stream: &str, _settings: &RecordSettings) -> Box<dyn SegmentSink> {
        Box::new(NoDisk)
    }
}

impl SegmentSink for NoDisk {
    fn open<'a>(&'a mut self, _start: &'a SegmentStart) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn write(&mut self, _part: Part) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn close(&mut self, _end: SegmentEnd) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn abandon(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}
