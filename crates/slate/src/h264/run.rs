//! The H.264 slate as a [`GapRun`]: an IDR picture every group of pictures,
//! skipped P pictures between, at the stream's picture rate.
//!
//! The picture is made at the camera's own size, profile and level when the
//! track list carries its SPS, else at the configured size (see
//! [`Params::after_camera`]). Timestamps are on the 90 kHz clock, computed from
//! the picture count (never accumulated), so a slate that runs for days does
//! not drift. The first poll returns the IDR at once.
//!
//! # Text that changes
//!
//! Each picture's text is expanded for the time the picture stands for (the
//! `%elapsed` line, the `%time` placeholder, a new cause). When it differs
//! from the picture the decoder holds, the canvas is drawn again and the
//! picture sent is a P picture carrying only the macroblocks that changed, as
//! `I_PCM` ([`super::update`]): a ticking clock costs a few hundred bytes a
//! second, not a new IDR. The next IDR, at the group boundary, carries the text
//! of that moment, so a consumer that joins late is given an IDR and a few small
//! pictures. A change that would cost more than an IDR picture, or that
//! would take the group over [`GROUP_BUDGET`], is an IDR picture at once.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::{
    Codec, CodecParams, GapCause, GapConfig, GapError, GapFrame, GapRequest, GapRun, MediaKind, TrackInfo,
};

use super::params::Params;
use super::picture::{encode_idr, encode_skip};
use super::update::encode_update;
use crate::canvas::{Canvas, Layout, Rgb, layout};
use crate::text::slate_text;

/// Pictures a second when the configuration does not say.
pub const DEFAULT_FPS: u32 = 10;

/// The IDR picture's size bound: a group's cached pictures stay far under the
/// channel's 4 MiB, and text that would exceed it is drawn smaller.
pub const MAX_IDR_BYTES: usize = 1024 * 1024;

/// The most pictures one poll writes: a longer pause of the caller skips to
/// the picture now due instead of sending a burst.
pub const MAX_CATCH_UP: u64 = 3;

/// What a group of pictures (an IDR and the pictures after it) may come to
/// before the next change is an IDR picture that starts a new one; a group
/// whose IDR alone is larger may hold two of them.
pub const GROUP_BUDGET: usize = 256 * 1024;

/// One H.264 slate.
pub struct H264Slate {
    params: Params,
    track: TrackInfo,
    name: String,
    config: Arc<GapConfig>,
    cause: GapCause,
    since: SystemTime,
    /// The wall time at the open: picture `n` stands for `base_now + n / fps`.
    base_now: SystemTime,
    last_elapsed: Duration,
    foreground: Rgb,
    background: Rgb,
    /// The text the decoder's picture shows.
    text: String,
    /// The decoder's picture: what every picture sent so far adds up to.
    canvas: Canvas,
    /// A canvas to draw the next text in: the one before last, its buffers kept so that a clock's
    /// tick does not allocate and page in three megabytes at 1080p.
    spare: Option<Canvas>,
    /// The IDR picture of `canvas`, valid unless `idr_stale`.
    idr: Bytes,
    idr_stale: bool,
    idr_pic_id: u32,
    /// The largest font scale the last IDR picture fitted in its size bound.
    scale_cap: usize,
    fps: u32,
    gop: u32,
    /// The index of the next picture, from the open.
    next: u64,
    /// Pictures coded since the last IDR (0 right after it); `None` before the first.
    since_idr: Option<u32>,
    /// Bytes of the group's pictures so far.
    group_bytes: usize,
}

/// The `avcC`-style framing of the core: a four-byte length before each NAL unit.
fn access_unit(nals: &[&[u8]]) -> Bytes {
    let mut out = Vec::with_capacity(nals.iter().map(|n| n.len() + 4).sum());
    for nal in nals {
        out.extend_from_slice(&u32::try_from(nal.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(nal);
    }
    Bytes::from(out)
}

impl H264Slate {
    /// Opens a slate for `request`: its picture is made now.
    pub fn open(request: &GapRequest) -> Result<Self, GapError> {
        request.config.check()?;
        let camera = request.shape.iter().find(|t| t.kind == MediaKind::Video && t.codec == Codec::H264);
        let sps = camera.and_then(|track| match &track.params {
            CodecParams::H264 { sps, .. } => Some(sps.clone()),
            _ => None,
        });
        let params = Params::after_camera(sps.as_deref(), (request.config.width, request.config.height));
        let colour = |c: [u8; 3]| Rgb(c[0], c[1], c[2]);
        let fps = request.config.fps.unwrap_or(DEFAULT_FPS).clamp(1, 30);
        let (sps_nal, pps_nal) = (Bytes::from(params.sps_nal()), Bytes::from(params.pps_nal()));
        let track =
            TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: sps_nal.clone(), pps: pps_nal.clone() });
        let now = SystemTime::now();
        let background = colour(request.config.background);
        let canvas = Canvas::new(params.width as usize, params.height as usize, background)
            .map_err(|_| GapError::Invalid("slate size"))?;
        let mut slate = Self {
            params,
            track,
            name: request.stream.clone(),
            config: Arc::clone(&request.config),
            cause: request.cause,
            since: request.since,
            base_now: now,
            last_elapsed: Duration::ZERO,
            foreground: colour(request.config.foreground),
            background,
            text: String::new(),
            canvas,
            spare: None,
            idr: Bytes::new(),
            idr_stale: true,
            idr_pic_id: 0,
            scale_cap: usize::MAX,
            fps,
            gop: 2 * fps,
            next: 0,
            since_idr: None,
            group_bytes: 0,
        };
        let text = slate.expand(request.cause, now);
        slate.make_idr(&text)?;
        Ok(slate)
    }

    fn expand(&self, cause: GapCause, now: SystemTime) -> String {
        slate_text(&self.config, &self.name, cause, self.since, now, 0)
    }

    /// The text laid out for the picture, no larger than the last IDR picture could hold.
    fn laid(&self, text: &str) -> Layout {
        let mut laid = layout(text, self.params.width as usize, self.params.height as usize);
        laid.scale = laid.scale.min(self.scale_cap);
        laid
    }

    /// A canvas with the laid-out text drawn, in the spare one when there is one.
    fn draw(&mut self, laid: &Layout) -> Result<Canvas, GapError> {
        let mut canvas = match self.spare.take() {
            Some(mut spare) => {
                spare.clear();
                spare
            }
            None => {
                let (width, height) = (self.params.width as usize, self.params.height as usize);
                Canvas::new(width, height, self.background).map_err(|_| GapError::Invalid("slate size"))?
            }
        };
        canvas.draw_layout(laid, self.foreground);
        Ok(canvas)
    }

    /// `canvas` becomes the decoder's picture; the one it replaces is kept as the spare.
    fn adopt(&mut self, canvas: Canvas) {
        self.spare = Some(std::mem::replace(&mut self.canvas, canvas));
    }

    /// Draws `text` and makes its IDR picture, which becomes the decoder's
    /// picture and the cached one. The text is drawn smaller until the picture
    /// is under [`MAX_IDR_BYTES`]. On an error nothing changes.
    fn make_idr(&mut self, text: &str) -> Result<(), GapError> {
        let mut laid = self.laid(text);
        let mut shrunk = false;
        loop {
            let canvas = self.draw(&laid)?;
            let id = self.idr_pic_id;
            if let Some(slice) = encode_idr(&self.params, &canvas, id, MAX_IDR_BYTES) {
                let (sps, pps) = self.sets();
                self.idr_pic_id = (id + 1) % 65_536;
                self.idr = access_unit(&[&sps, &pps, &slice]);
                self.adopt(canvas);
                self.text = text.to_owned();
                self.idr_stale = false;
                if shrunk {
                    self.scale_cap = laid.scale;
                }
                return Ok(());
            }
            self.spare = Some(canvas);
            if laid.scale <= 1 {
                return Err(GapError::Failed("a slate picture over 1 MiB at the smallest text".to_owned()));
            }
            laid.scale -= 1;
            shrunk = true;
        }
    }

    /// The parameter sets, as the track announces them.
    fn sets(&self) -> (Bytes, Bytes) {
        match &self.track.params {
            CodecParams::H264 { sps, pps } => (sps.clone(), pps.clone()),
            _ => (Bytes::new(), Bytes::new()),
        }
    }

    /// The picture size the slate is made at.
    pub fn size(&self) -> (u32, u32) {
        (self.params.width, self.params.height)
    }

    /// The parameters (profile, level, size) the slate announces.
    pub fn params(&self) -> &Params {
        &self.params
    }

    /// Pictures a second.
    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// The text the picture the decoder holds shows.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The decoder's picture: the canvas every picture sent so far adds up to.
    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    fn due(&self, index: u64) -> Duration {
        let nanos = u128::from(index) * 1_000_000_000 / u128::from(self.fps);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    /// What a group may come to.
    fn budget(&self) -> usize {
        GROUP_BUDGET.max(self.idr.len().saturating_mul(2))
    }

    /// The IDR picture that opens a group, drawing `fresh` when the text moved on.
    fn keyframe(&mut self, fresh: Option<&str>) -> Bytes {
        let text = fresh.map_or_else(|| self.text.clone(), str::to_owned);
        if (fresh.is_some() || self.idr_stale) && self.make_idr(&text).is_err() {
            // The old picture is still the decoder's: send it again.
            self.idr_stale = false;
        }
        self.since_idr = Some(0);
        self.group_bytes = self.idr.len();
        self.idr.clone()
    }

    /// The P picture that changes the text to `text`, or `None` when an IDR
    /// picture is the better one (smaller, or the group is full).
    fn change(&mut self, text: &str, coded: u32) -> Option<Bytes> {
        let limit = self.budget().saturating_sub(self.group_bytes).min(self.idr.len());
        let laid = self.laid(text);
        let canvas = self.draw(&laid).ok()?;
        let Some(nal) = encode_update(&self.params, &self.canvas, &canvas, coded % 256, limit) else {
            self.spare = Some(canvas);
            return None;
        };
        self.adopt(canvas);
        self.text = text.to_owned();
        self.idr_stale = true;
        self.since_idr = Some(coded);
        self.group_bytes += nal.len();
        Some(access_unit(&[&nal]))
    }

    /// One picture: the data and whether it is a keyframe.
    fn picture(&mut self, at: SystemTime) -> (Bytes, bool) {
        let text = self.expand(self.cause, at);
        let moved = (text != self.text).then_some(text);
        let coded = self.since_idr.map_or(1, |n| n + 1);
        if self.since_idr.is_none() || coded >= self.gop {
            return (self.keyframe(moved.as_deref()), true);
        }
        if let Some(text) = &moved {
            return match self.change(text, coded) {
                Some(data) => (data, false),
                None => (self.keyframe(Some(text)), true),
            };
        }
        self.since_idr = Some(coded);
        let skip = access_unit(&[&encode_skip(&self.params, coded % 256)]);
        self.group_bytes += skip.len();
        (skip, false)
    }
}

impl GapRun for H264Slate {
    fn tracks(&self) -> Vec<TrackInfo> {
        vec![self.track.clone()]
    }

    fn poll(&mut self, elapsed: Duration, out: &mut Vec<GapFrame>) {
        self.last_elapsed = elapsed;
        let due = u64::try_from(elapsed.as_nanos() * u128::from(self.fps) / 1_000_000_000)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        if due.saturating_sub(self.next) > MAX_CATCH_UP {
            self.next = due - 1;
        }
        while self.next < due {
            let pts = u128::from(self.next) * 90_000 / u128::from(self.fps);
            let pts = i64::try_from(pts).unwrap_or(i64::MAX);
            let at = self.base_now.checked_add(self.due(self.next)).unwrap_or(self.base_now);
            let (data, keyframe) = self.picture(at);
            out.push(GapFrame { track: 0, pts, keyframe, data });
            self.next += 1;
        }
    }

    fn next_due(&self) -> Duration {
        self.due(self.next)
    }

    fn update(&mut self, cause: GapCause, now: SystemTime) {
        self.base_now = now.checked_sub(self.last_elapsed).unwrap_or(now);
        self.cause = cause;
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
