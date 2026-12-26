//! The H.264 slate as a [`GapRun`]: an IDR picture every group of pictures,
//! skipped P pictures between, at the stream's picture rate.
//!
//! The picture is made at the camera's own size, profile and level when the
//! track list carries its SPS, else at the configured size (see
//! [`Params::after_camera`]). Timestamps are on the 90 kHz clock, computed from
//! the picture count (never accumulated), so a slate that runs for days does
//! not drift. The first poll returns the IDR at once.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::{
    Codec, CodecParams, GapCause, GapConfig, GapError, GapFrame, GapRequest, GapRun, MediaKind, TrackInfo,
};

use super::params::Params;
use super::picture::{encode_idr, encode_skip};
use crate::canvas::{Canvas, Rgb, layout};
use crate::text::slate_text;

/// Pictures a second when the configuration does not say.
pub const DEFAULT_FPS: u32 = 10;

/// The IDR picture's size bound: a group's cached pictures stay far under the
/// channel's 4 MiB, and text that would exceed it is drawn smaller.
pub const MAX_IDR_BYTES: usize = 1024 * 1024;

/// The most pictures one poll writes: a longer pause of the caller skips to
/// the picture now due instead of sending a burst.
pub const MAX_CATCH_UP: u64 = 3;

/// One H.264 slate.
pub struct H264Slate {
    params: Params,
    track: TrackInfo,
    name: String,
    config: Arc<GapConfig>,
    cause: GapCause,
    since: SystemTime,
    /// The wall time at `last_elapsed`, to give the text its clock.
    base_now: SystemTime,
    last_elapsed: Duration,
    foreground: Rgb,
    background: Rgb,
    text: String,
    idr: Bytes,
    idr_pic_id: u32,
    fps: u32,
    gop: u32,
    /// The index of the next picture, from the open.
    next: u64,
    /// Pictures coded since the last IDR (0 right after it); `None` before the first.
    since_idr: Option<u32>,
    refresh: bool,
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
            background: colour(request.config.background),
            text: String::new(),
            idr: Bytes::new(),
            idr_pic_id: 0,
            fps,
            gop: 2 * fps,
            next: 0,
            since_idr: None,
            refresh: false,
        };
        slate.text = slate.expand(request.cause, now);
        slate.idr = slate.make_idr(&slate.text.clone(), &sps_nal, &pps_nal)?;
        Ok(slate)
    }

    fn expand(&self, cause: GapCause, now: SystemTime) -> String {
        slate_text(&self.config, &self.name, cause, self.since, now, 0)
    }

    /// The access unit of an IDR picture drawing `text`: the parameter sets,
    /// then the slice. The text is drawn smaller until the picture is under
    /// [`MAX_IDR_BYTES`].
    fn make_idr(&mut self, text: &str, sps: &[u8], pps: &[u8]) -> Result<Bytes, GapError> {
        let (width, height) = (self.params.width as usize, self.params.height as usize);
        let mut laid = layout(text, width, height);
        loop {
            let mut canvas =
                Canvas::new(width, height, self.background).map_err(|_| GapError::Invalid("slate size"))?;
            canvas.draw_layout(&laid, self.foreground);
            let id = self.idr_pic_id;
            if let Some(slice) = encode_idr(&self.params, &canvas, id, MAX_IDR_BYTES) {
                self.idr_pic_id = (id + 1) % 65_536;
                return Ok(access_unit(&[sps, pps, &slice]));
            }
            if laid.scale <= 1 {
                return Err(GapError::Failed("a slate picture over 1 MiB at the smallest text".to_owned()));
            }
            laid.scale -= 1;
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

    fn due(&self, index: u64) -> Duration {
        let nanos = u128::from(index) * 1_000_000_000 / u128::from(self.fps);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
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
            let key = self.refresh || self.since_idr.is_none_or(|n| n + 1 >= self.gop);
            let data = if key {
                if self.refresh {
                    let (sps, pps) = self.sets();
                    let text = self.text.clone();
                    if let Ok(idr) = self.make_idr(&text, &sps, &pps) {
                        self.idr = idr;
                    }
                    self.refresh = false;
                }
                self.since_idr = Some(0);
                self.idr.clone()
            } else {
                let coded = self.since_idr.map_or(1, |n| n + 1);
                self.since_idr = Some(coded);
                access_unit(&[&encode_skip(&self.params, coded % 256)])
            };
            out.push(GapFrame { track: 0, pts, keyframe: key, data });
            self.next += 1;
        }
    }

    fn next_due(&self) -> Duration {
        self.due(self.next)
    }

    fn update(&mut self, cause: GapCause, now: SystemTime) {
        self.base_now = now.checked_sub(self.last_elapsed).unwrap_or(now);
        self.cause = cause;
        let text = self.expand(cause, now);
        if text != self.text {
            self.text = text;
            self.refresh = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn request(width: u32, height: u32, config: impl FnOnce(&mut GapConfig)) -> GapRequest {
        let mut cfg = GapConfig::default();
        (cfg.width, cfg.height) = (width, height);
        config(&mut cfg);
        GapRequest {
            stream: "porch".to_owned(),
            cause: GapCause::Away,
            shape: vec![TrackInfo::video(Codec::H264)],
            since: SystemTime::UNIX_EPOCH,
            config: Arc::new(cfg),
        }
    }

    fn poll(slate: &mut H264Slate, at: Duration) -> Vec<GapFrame> {
        let mut out = Vec::new();
        slate.poll(at, &mut out);
        out
    }

    #[test]
    fn the_first_poll_is_the_idr_with_the_parameter_sets_in_band() {
        let mut slate = H264Slate::open(&request(640, 360, |_| {})).unwrap();
        let frames = poll(&mut slate, Duration::ZERO);
        assert_eq!(frames.len(), 1);
        let first = frames.first().unwrap();
        assert!(first.keyframe && first.pts == 0 && first.track == 0);
        let mut at = 0;
        let mut types = Vec::new();
        while at + 4 <= first.data.len() {
            let len = u32::from_be_bytes(first.data[at..at + 4].try_into().unwrap()) as usize;
            types.push(first.data[at + 4] & 0x1f);
            at += 4 + len;
        }
        assert_eq!(types, [7, 8, 5]);
        assert_eq!(at, first.data.len());
        let tracks = slate.tracks();
        let CodecParams::H264 { sps, pps } = &tracks[0].params else { panic!("no parameter sets") };
        assert_eq!((sps[0] & 0x1f, pps[0] & 0x1f), (7, 8));
    }

    #[test]
    fn a_keyframe_opens_every_group_and_the_pts_stay_on_the_clock() {
        let mut slate = H264Slate::open(&request(320, 240, |c| c.fps = Some(25))).unwrap();
        let mut frames = Vec::new();
        for ms in (0..=4000).step_by(10) {
            slate.poll(Duration::from_millis(ms), &mut frames);
        }
        assert_eq!(frames.len(), 101);
        let keys: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.keyframe).map(|(i, _)| i).collect();
        assert_eq!(keys, [0, 50, 100]);
        for (n, frame) in frames.iter().enumerate() {
            assert_eq!(frame.pts, n as i64 * 3600);
        }
    }

    #[test]
    fn a_stalled_timer_catches_up_one_picture_not_a_burst() {
        let mut slate = H264Slate::open(&request(320, 240, |_| {})).unwrap();
        poll(&mut slate, Duration::ZERO);
        let frames = poll(&mut slate, Duration::from_secs(600));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].pts, 600 * 90_000);
        assert_eq!(slate.next_due(), Duration::from_millis(600_100));
    }

    #[test]
    fn the_pts_do_not_drift_over_days() {
        let mut slate = H264Slate::open(&request(16, 16, |c| c.fps = Some(7))).unwrap();
        let day = Duration::from_secs(86_400 * 3);
        poll(&mut slate, day);
        let frames = poll(&mut slate, day + Duration::from_secs(1));
        // Seven pictures a second do not divide 90 kHz: the pts are rounded down from the count, never summed.
        let last = frames.last().unwrap();
        let count = slate.next - 1;
        assert_eq!(last.pts, i64::try_from(u128::from(count) * 90_000 / 7).unwrap());
    }

    #[test]
    fn a_change_of_text_makes_the_next_picture_a_keyframe_and_the_same_text_does_not() {
        let mut slate = H264Slate::open(&request(320, 240, |_| {})).unwrap();
        let first = poll(&mut slate, Duration::ZERO).remove(0).data;
        slate.update(GapCause::Away, SystemTime::now());
        let quiet = poll(&mut slate, Duration::from_millis(100));
        assert!(!quiet[0].keyframe, "the same text: nothing to redraw");
        slate.update(GapCause::Refused, SystemTime::now());
        let redrawn = poll(&mut slate, Duration::from_millis(200));
        assert!(redrawn[0].keyframe, "a new text is drawn at once");
        assert_ne!(redrawn[0].data, first);
        assert_eq!(redrawn[0].data, slate.idr, "kept as the group's picture");
        let after = poll(&mut slate, Duration::from_millis(300));
        assert!(!after[0].keyframe);
    }

    #[test]
    fn an_idr_of_1080p_is_far_under_the_bound() {
        let mut slate = H264Slate::open(&request(1920, 1080, |_| {})).unwrap();
        let idr = poll(&mut slate, Duration::ZERO).remove(0);
        assert!(idr.data.len() < 128 * 1024, "{} bytes", idr.data.len());
        let skip = poll(&mut slate, Duration::from_millis(100)).remove(0);
        assert!(skip.data.len() <= 24, "{} bytes", skip.data.len());
    }

    #[test]
    fn long_text_at_8k_is_drawn_smaller_until_it_fits() {
        let text = "WWWW WWWW ".repeat(25);
        let mut slate = H264Slate::open(&request(8192, 4320, |c| c.text.away = Some(text.clone()))).unwrap();
        let idr = poll(&mut slate, Duration::ZERO).remove(0);
        assert!(idr.data.len() <= MAX_IDR_BYTES + 100, "{} bytes", idr.data.len());
    }

    #[test]
    fn the_camera_size_wins_over_the_configured_one() {
        let params = Params::after_camera(None, (640, 360));
        let sps = Bytes::from(params.sps_nal());
        let mut req = request(1280, 720, |_| {});
        req.shape = vec![TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps, pps: Bytes::new() })];
        let slate = H264Slate::open(&req).unwrap();
        assert_eq!(slate.size(), (640, 360));
        // Parameter sets that are not a camera's (garbage) fall back to the configured size.
        req.shape = vec![
            TrackInfo::video(Codec::H264)
                .with_params(CodecParams::H264 { sps: Bytes::from_static(&[0x67, 1, 2]), pps: Bytes::new() }),
        ];
        assert_eq!(H264Slate::open(&req).unwrap().size(), (1280, 720));
    }
}
