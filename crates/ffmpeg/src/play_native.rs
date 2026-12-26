//! A WAV played by oxrtc itself (`ffmpeg.native_audio`, W5): no FFmpeg, no
//! process, the same S16LE mono frames at the output rate.
//!
//! The WAV reader of `oxrtc-audio` takes 16-bit PCM, A-law and mu-law of one to
//! eight channels; the channels are mixed down and the sound resampled with
//! the polyphase resampler of the sound transcodes. A file that is not such a
//! WAV is no business of this reader: [`NativeSource::open`] answers `None`
//! before anything is played and FFmpeg takes it.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_audio::g711;
use oxrtc_audio::pcm::{decode_le, mix_down};
use oxrtc_audio::resample::Resampler;
use oxrtc_audio::wav::{Encoding, Format, Reader};
use oxrtc_core::BoxFuture;
use tokio::io::AsyncReadExt;

use crate::native::{AudioHttp, HttpBody};
use crate::play::PlayError;
use crate::play_args::PlayLimits;
use crate::play_input::PlayInput;
use crate::play_loop::PcmSource;

/// The most read from a file at once.
const CHUNK: usize = 16 * 1024;

/// How long a server may take to answer a WAV's request.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(15);

enum Input {
    File(tokio::fs::File),
    Http(Box<dyn HttpBody>),
}

/// The WAV, read and turned into PCM at the output rate.
pub(crate) struct NativeSource {
    input: Input,
    reader: Reader,
    format: Format,
    resampler: Resampler,
    /// Samples read with the header, still to convert.
    first: Vec<u8>,
    done: bool,
    /// Bytes read from the input, and the most that may be.
    read: u64,
    read_cap: u64,
    /// Bytes of PCM given, and the most that is (the duration limit).
    given: u64,
    give_cap: u64,
    gain: Option<f32>,
}

impl NativeSource {
    /// The reader for `input`, its header already read, when it is a WAV this
    /// reader takes.
    pub(crate) async fn open(input: &PlayInput, limits: &PlayLimits, http: Option<Arc<dyn AudioHttp>>) -> Option<Self> {
        if limits.looped {
            return None;
        }
        let mut source = if let Some(path) = input.path() {
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
                return None;
            }
            Input::File(tokio::fs::File::open(path).await.ok()?)
        } else {
            let http = http?;
            if !input.argument().starts_with("http") || !input.realtime() {
                return None;
            }
            let body = http.get(input.argument().to_owned(), ANSWER).await.ok()?;
            if !(200..300).contains(&body.status()) || !is_wav_type(body.content_type()) {
                return None;
            }
            Input::Http(body)
        };
        let mut reader = Reader::new();
        let mut samples = Vec::new();
        // The header, within its limit: it is one this reader takes or FFmpeg's.
        while reader.format().is_none() {
            let piece = read_piece(&mut source).await.ok()??;
            reader.push(&piece, &mut samples).ok()?;
        }
        let format = reader.format()?;
        let resampler = Resampler::new(format.rate, limits.rate).ok()?;
        let seconds = limits.duration().as_secs().saturating_add(1);
        let read_cap = seconds.saturating_mul(u64::from(format.rate)).saturating_mul(format.block_align() as u64);
        let give_cap = (limits.duration().as_secs_f64() * f64::from(limits.rate)) as u64 * 2;
        Some(Self {
            input: source,
            reader,
            format,
            resampler,
            first: samples,
            done: false,
            read: 0,
            read_cap,
            given: 0,
            give_cap,
            gain: limits.volume,
        })
    }

    /// The PCM at the output rate for `samples` as the header says they are coded.
    fn convert(&mut self, samples: &[u8]) -> Bytes {
        let mut linear: Vec<i16> = Vec::with_capacity(samples.len());
        match self.format.encoding {
            Encoding::Pcm16 => decode_le(samples, &mut linear),
            Encoding::Alaw => linear.extend(samples.iter().map(|b| g711::decode_alaw(*b))),
            Encoding::Ulaw => linear.extend(samples.iter().map(|b| g711::decode_ulaw(*b))),
        }
        mix_down(&mut linear, self.format.channels);
        if let Some(gain) = self.gain {
            for sample in &mut linear {
                *sample = (f32::from(*sample) * gain).round().clamp(-32768.0, 32767.0) as i16;
            }
        }
        let mut out = Vec::with_capacity(self.resampler.output_bound(linear.len()));
        self.resampler.process(&linear, &mut out);
        let mut bytes = Vec::with_capacity(out.len() * 2);
        for sample in out {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        Bytes::from(bytes)
    }
}

fn is_wav_type(content_type: Option<&str>) -> bool {
    let media = content_type.unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(media.as_str(), "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave")
}

async fn read_piece(input: &mut Input) -> Result<Option<Bytes>, PlayError> {
    match input {
        Input::File(file) => {
            let mut chunk = vec![0u8; CHUNK];
            let n = file.read(&mut chunk).await.map_err(|e| PlayError::Read(format!("reading the file: {e}")))?;
            chunk.truncate(n);
            Ok((n > 0).then(|| Bytes::from(chunk)))
        }
        Input::Http(body) => match body.chunk().await {
            None => Ok(None),
            Some(Ok(piece)) => Ok(Some(piece)),
            Some(Err(error)) => Err(PlayError::Read(error.to_string())),
        },
    }
}

impl PcmSource for NativeSource {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Bytes>, PlayError>> {
        Box::pin(async move {
            loop {
                if !self.first.is_empty() {
                    let samples = std::mem::take(&mut self.first);
                    let mut pcm = self.convert(&samples);
                    let room = usize::try_from(self.give_cap.saturating_sub(self.given)).unwrap_or(usize::MAX);
                    if pcm.len() >= room {
                        // The duration limit: what is left, then the end.
                        pcm.truncate(room);
                        self.done = true;
                    }
                    self.given += pcm.len() as u64;
                    if !pcm.is_empty() {
                        return Ok(Some(pcm));
                    }
                }
                if self.done || self.reader.finished() {
                    return Ok(None);
                }
                let Some(piece) = read_piece(&mut self.input).await? else {
                    self.done = true;
                    return Ok(None);
                };
                self.read = self.read.saturating_add(piece.len() as u64);
                if self.read > self.read_cap {
                    return Err(PlayError::TooMuch(self.read_cap));
                }
                let mut samples = Vec::new();
                self.reader.push(&piece, &mut samples).map_err(|e| PlayError::Read(e.to_string()))?;
                self.first = samples;
            }
        })
    }

    fn finish(&mut self) -> BoxFuture<'_, Result<(), PlayError>> {
        Box::pin(async { Ok(()) })
    }

    fn abort(&mut self) -> BoxFuture<'_, ()> {
        self.done = true;
        Box::pin(async {})
    }
}
