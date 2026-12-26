//! The feeder: one line's sound, from the frames of the input to the packets
//! of the speaker's format, with no I/O and with the clock passed in.
//!
//! The chain, in the order the sound takes it:
//!
//! 1. a reorder buffer ([`crate::jitter`]) puts the frames back in order;
//! 2. a gap in the timestamps is a loss: Opus is concealed by libopus, the
//!    other codecs are filled with silence, so that the speaker's clock keeps
//!    advancing (retina's `SendingPacket` documentation asks for it); a gap
//!    past [`MAX_FILL_MS`] is a pause (a muted microphone): the clock jumps,
//!    the next packet carries the marker, nothing is invented;
//! 3. decode to one channel, the volume, the level meter;
//! 4. resample to the speaker's rate ([`oxrtc_audio::resample`], D37);
//! 5. cut into the speaker's packet duration (its `ptime`), encode;
//! 6. paced ([`crate::pace`]).
//!
//! Every buffer is bounded: the reorder buffer in frames and bytes, the
//! output queue in time, a frame in bytes ([`MAX_PAYLOAD`]).

use std::collections::VecDeque;
use std::time::Duration;

use oxrtc_audio::opus::RATES as OPUS_RATES;
use oxrtc_audio::resample::Resampler;
use oxrtc_core::talk::{ConverterStats, TalkError, TalkFormat, TalkFrame};
use tokio::time::Instant;

use crate::codec::{Decoder, Encoder, InKind, InSpec, OutSpec, input_spec, output_spec};
use crate::jitter::{Held, Jitter, MAX_REORDER_FRAMES, MAX_REORDER_WAIT};
use crate::levels::Levels;
use crate::pace::Pacer;

/// The largest payload a frame may carry: more is dropped and counted.
pub const MAX_PAYLOAD: usize = 64 * 1024;
/// A gap up to this long is made up; a longer one is a pause.
pub const MAX_FILL_MS: i64 = 2000;
/// The packet duration when the speaker states none.
pub const DEFAULT_PTIME_MS: u32 = 20;

/// What a feeder is tuned with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// How far ahead of real time a frame may be sent (`talk.max_lead_ms`).
    pub max_lead: Duration,
    /// The gain applied to the sound, 0 to 4 (`talk.volume`).
    pub volume: f32,
    /// Frames the reorder buffer holds behind a gap.
    pub reorder_frames: usize,
    /// How long a gap is waited on.
    pub reorder_wait: Duration,
    /// How much sound the output queue holds before it drops its oldest.
    pub max_queue: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_lead: Duration::from_millis(200),
            volume: 1.0,
            reorder_frames: MAX_REORDER_FRAMES,
            reorder_wait: MAX_REORDER_WAIT,
            max_queue: Duration::from_secs(4),
        }
    }
}

/// What a feeder has counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeederStats {
    /// Frames taken in.
    pub frames_in: u64,
    /// Frames refused: empty, too large, or not decodable.
    pub dropped: u64,
    /// Frames that came after their time had passed, and duplicates.
    pub late: u64,
    /// Packets lost and made up (concealed or filled).
    pub concealed: u64,
    /// Pauses and restarts of the input's clock.
    pub discontinuities: u64,
    /// Packets made for the speaker.
    pub packets_out: u64,
    /// Packets dropped from a full output queue.
    pub dropped_out: u64,
    /// Packets waiting for their time.
    pub queue_depth: usize,
    /// The peak of the last 100 ms, 0 to 32767.
    pub peak: u16,
    /// The RMS of the last 100 ms, 0 to 32767.
    pub rms: u16,
}

struct Queued {
    frame: TalkFrame,
    media: Duration,
}

/// One line's chain.
pub struct Feeder {
    input: InSpec,
    output: OutSpec,
    decoder: Decoder,
    encoder: Encoder,
    resampler: Resampler,
    jitter: Jitter,
    /// The timestamp the next frame should carry, in the input's clock.
    expected: Option<i64>,
    tolerance: i64,
    max_fill: i64,
    gain: Option<f32>,
    decoded: Vec<i16>,
    pending: Vec<i16>,
    frame_samples: usize,
    frame_clock: i64,
    next_pts: i64,
    mark_next: bool,
    out: VecDeque<Queued>,
    out_frames: u64,
    max_queue_frames: usize,
    pacer: Pacer,
    levels: Levels,
    stats: FeederStats,
}

impl std::fmt::Debug for Feeder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feeder").field("input", &self.input).field("output", &self.output).finish_non_exhaustive()
    }
}

fn rescale(value: i64, from: u32, to: u32) -> i64 {
    let scaled = i128::from(value) * i128::from(to) / i128::from(from.max(1));
    i64::try_from(scaled).unwrap_or(if scaled < 0 { i64::MIN } else { i64::MAX })
}

/// The packet duration (ms) the speaker's format gets: its `ptime`, held to
/// its `maxptime`, when the encoder takes it and the sample and clock counts
/// are whole; 20 ms otherwise.
#[must_use]
pub fn packet_ms(speaker: &TalkFormat, out: &OutSpec) -> u32 {
    let asked = speaker.ptime_ms.map_or(DEFAULT_PTIME_MS, u32::from);
    let asked = speaker.max_ptime_ms.map_or(asked, |max| asked.min(u32::from(max)));
    let whole = |ms: u32| {
        let samples = u64::from(out.rate) * u64::from(ms);
        let clock = u64::from(out.clock) * u64::from(ms);
        ms > 0
            && samples.is_multiple_of(1000)
            && clock.is_multiple_of(1000)
            && Encoder::takes(out, (samples / 1000) as usize)
    };
    if (5..=200).contains(&asked) && whole(asked) { asked } else { DEFAULT_PTIME_MS }
}

impl Feeder {
    /// A chain from `input` frames to `speaker` frames.
    ///
    /// # Errors
    ///
    /// [`TalkError::Unsupported`]: a format this crate does not read or
    /// write, or two rates it does not resample between.
    pub fn new(input: &TalkFormat, speaker: &TalkFormat, settings: &Settings) -> Result<Self, TalkError> {
        let mut in_spec = input_spec(input).ok_or_else(|| TalkError::Unsupported(format!("input {input}")))?;
        let out_spec = output_spec(speaker).ok_or_else(|| TalkError::Unsupported(format!("speaker {speaker}")))?;
        if in_spec.kind == InKind::Opus {
            in_spec.rate = if OPUS_RATES.contains(&out_spec.rate) { out_spec.rate } else { 48_000 };
        }
        let resampler = Resampler::new(in_spec.rate, out_spec.rate)
            .map_err(|e| TalkError::Unsupported(format!("{input} to {speaker}: {e}")))?;
        let ms = packet_ms(speaker, &out_spec);
        let frame_samples = (u64::from(out_spec.rate) * u64::from(ms) / 1000) as usize;
        let frame_clock = (u64::from(out_spec.clock) * u64::from(ms) / 1000) as i64;
        let gain = (settings.volume - 1.0).abs() > f32::EPSILON;
        Ok(Self {
            decoder: Decoder::new(&in_spec)?,
            encoder: Encoder::new(&out_spec)?,
            resampler,
            jitter: Jitter::new(settings.reorder_frames, settings.reorder_wait),
            expected: None,
            tolerance: i64::from(in_spec.clock / 200),
            max_fill: i64::from(in_spec.clock) * MAX_FILL_MS / 1000,
            gain: gain.then_some(settings.volume.clamp(0.0, 4.0)),
            decoded: Vec::new(),
            pending: Vec::new(),
            frame_samples,
            frame_clock,
            next_pts: 0,
            mark_next: true,
            out: VecDeque::new(),
            out_frames: 0,
            max_queue_frames: (settings.max_queue.as_millis() / u128::from(ms)).max(2) as usize,
            pacer: Pacer::new(settings.max_lead),
            levels: Levels::new(out_spec.rate),
            stats: FeederStats::default(),
            input: in_spec,
            output: out_spec,
        })
    }

    /// The packet duration, in samples at the speaker's encoder rate.
    #[must_use]
    pub fn frame_samples(&self) -> usize {
        self.frame_samples
    }

    /// What it has counted.
    #[must_use]
    pub fn stats(&self) -> FeederStats {
        FeederStats { queue_depth: self.out.len(), peak: self.levels.peak(), rms: self.levels.rms(), ..self.stats }
    }

    /// What the core's listing shows.
    #[must_use]
    pub fn converter_stats(&self) -> ConverterStats {
        ConverterStats { concealed: self.stats.concealed, late: self.stats.late, peak: self.levels.peak() }
    }

    /// Bytes the chain holds: the reorder buffer, the samples being cut, the
    /// resampler's history, the packets waiting.
    #[must_use]
    pub fn held_bytes(&self) -> usize {
        self.jitter.held_bytes()
            + (self.pending.len() + self.decoded.len() + self.resampler.held()) * 2
            + self.out.iter().map(|q| q.frame.payload.len()).sum::<usize>()
    }

    /// Takes one frame of the input.
    ///
    /// # Errors
    ///
    /// The encoder failed: the line ends.
    pub fn push(&mut self, frame: TalkFrame, now: Instant) -> Result<(), TalkError> {
        self.stats.frames_in += 1;
        if frame.payload.is_empty() || frame.payload.len() > MAX_PAYLOAD {
            self.stats.dropped += 1;
            return Ok(());
        }
        let held = Held { pts: frame.pts, payload: frame.payload, marker: frame.marker, arrived: now };
        if !self.jitter.insert(held) {
            self.stats.late += 1;
        }
        self.drain(now)
    }

    /// Lets go of what has waited long enough for a missing frame.
    ///
    /// # Errors
    ///
    /// The encoder failed.
    pub fn poll(&mut self, now: Instant) -> Result<(), TalkError> {
        self.drain(now)
    }

    /// The next packet for the speaker, when it is due.
    ///
    /// # Errors
    ///
    /// The encoder failed.
    pub fn pop(&mut self, now: Instant) -> Result<Option<TalkFrame>, TalkError> {
        self.drain(now)?;
        let Some(front) = self.out.front() else { return Ok(None) };
        if self.pacer.due(front.media, now) > now {
            return Ok(None);
        }
        Ok(self.out.pop_front().map(|queued| queued.frame))
    }

    /// When [`Self::pop`] or [`Self::poll`] next has something to do: the
    /// packet at the head of the queue is due, or a gap's wait ends. `None`
    /// when the chain is idle until a frame is pushed.
    pub fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        let packet = self.out.front().map(|front| self.pacer.due(front.media, now));
        let gap = self.jitter.deadline(self.expected, self.tolerance);
        [packet, gap].into_iter().flatten().min()
    }

    fn drain(&mut self, now: Instant) -> Result<(), TalkError> {
        while let Some(held) = self.jitter.release(self.expected, self.tolerance, now) {
            self.process(held)?;
        }
        Ok(())
    }

    fn process(&mut self, held: Held) -> Result<(), TalkError> {
        let Some(samples) = self.decoder.samples(&self.input, &held.payload) else {
            self.stats.dropped += 1;
            return Ok(());
        };
        let units = rescale(samples as i64, self.input.rate, self.input.clock).max(1);
        self.decoded.clear();
        match self.expected {
            None => {
                self.next_pts = rescale(held.pts, self.input.clock, self.output.clock);
                self.mark_next = true;
            }
            Some(expected) => {
                let delta = held.pts.saturating_sub(expected);
                if held.pts.saturating_add(units) <= expected.saturating_add(self.tolerance) && delta < 0 {
                    // Played already: a duplicate or a straggler.
                    self.stats.late += 1;
                    return Ok(());
                }
                if delta > self.tolerance && delta <= self.max_fill {
                    let lost = u64::try_from((delta + units - 1) / units).unwrap_or(1).max(1);
                    self.stats.concealed += lost;
                    let fill = usize::try_from(rescale(delta, self.input.clock, self.input.rate)).unwrap_or(0);
                    self.decoder.conceal(fill, &mut self.decoded);
                } else if delta > self.max_fill || delta < -self.max_fill {
                    self.pause(delta, held.pts)?;
                }
            }
        }
        if self.decoder.decode(&self.input, &held.payload, &mut self.decoded).is_err() {
            self.stats.dropped += 1;
            return Ok(());
        }
        // A frame that overlaps what was played does not take the clock back.
        let end = held.pts.saturating_add(units);
        self.expected = Some(self.expected.map_or(end, |expected| expected.max(end)));
        if let Some(gain) = self.gain {
            for sample in &mut self.decoded {
                *sample = (f32::from(*sample) * gain).round().clamp(-32_768.0, 32_767.0) as i16;
            }
        }
        let before = self.pending.len();
        self.resampler.process(&self.decoded, &mut self.pending);
        self.levels.push(self.pending.get(before..).unwrap_or_default());
        self.cut()
    }

    /// The input's clock jumped (a pause, a restart): what was being cut goes
    /// out padded with silence, the speaker's clock jumps by the pause, and the
    /// next packet carries the marker.
    fn pause(&mut self, delta: i64, pts: i64) -> Result<(), TalkError> {
        self.stats.discontinuities += 1;
        if !self.pending.is_empty() {
            let missing = self.frame_samples - self.pending.len() % self.frame_samples;
            self.pending.resize(self.pending.len() + missing % self.frame_samples, 0);
            self.cut()?;
        }
        self.resampler.reset();
        self.decoder.reset(&self.input);
        if delta > 0 {
            self.next_pts = self.next_pts.saturating_add(rescale(delta, self.input.clock, self.output.clock));
        }
        self.expected = Some(pts);
        self.mark_next = true;
        Ok(())
    }

    fn frame_time(&self, frames: u64) -> Duration {
        let micros = u128::from(frames) * self.frame_samples as u128 * 1_000_000 / u128::from(self.output.rate.max(1));
        Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
    }

    fn cut(&mut self) -> Result<(), TalkError> {
        let mut start = 0;
        while let Some(chunk) = self.pending.get(start..start + self.frame_samples) {
            let payload = self.encoder.encode(chunk)?;
            let queued = Queued {
                frame: TalkFrame { pts: self.next_pts, payload: payload.into(), marker: self.mark_next },
                media: self.frame_time(self.out_frames),
            };
            self.mark_next = false;
            self.next_pts = self.next_pts.saturating_add(self.frame_clock);
            self.out_frames += 1;
            self.stats.packets_out += 1;
            self.out.push_back(queued);
            if self.out.len() > self.max_queue_frames {
                self.out.pop_front();
                self.stats.dropped_out += 1;
            }
            start += self.frame_samples;
        }
        self.pending.drain(..start);
        Ok(())
    }
}
