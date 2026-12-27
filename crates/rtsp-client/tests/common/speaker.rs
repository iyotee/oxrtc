//! The speaker camera as the core's conformance suite sees a speaker.

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use oxrtc_core::talk_testing::SpeakerFixture;
use oxrtc_core::{Codec, Hub, TalkError, TalkFormat, TalkFrame, Talker};

use super::hub;
use super::speaker_camera::SpeakerCamera;

/// What a camera's default answer offers.
pub fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

/// A hub with one RTSP stream, `cam`, on the camera's URL, and the speaker of
/// that stream's one source.
pub fn speaker_of(url: &str) -> (Arc<Hub>, Arc<dyn Talker>) {
    let hub = hub(vec![]);
    let stream = hub.upsert("cam", &[url]).expect("a stream on the camera");
    let talkers = stream.talkers();
    let talker = talkers.first().expect("an RTSP source has a speaker").talker.clone();
    (hub, talker)
}

/// The camera and the RTSP talker that reaches it.
pub struct RtspSpeaker {
    pub camera: SpeakerCamera,
    talker: Arc<dyn Talker>,
    _hub: Arc<Hub>,
}

impl RtspSpeaker {
    pub async fn start() -> Arc<Self> {
        let camera = SpeakerCamera::start().await;
        let (_hub, talker) = speaker_of(&camera.url("", ""));
        Arc::new(Self { camera, talker, _hub })
    }
}

/// Fixtures started ahead: `conformance` asks for each synchronously.
pub struct Pool(Mutex<Vec<Arc<RtspSpeaker>>>);

impl Pool {
    pub async fn of(count: usize) -> Self {
        let mut all = Vec::new();
        for _ in 0..count {
            all.push(RtspSpeaker::start().await);
        }
        Self(Mutex::new(all))
    }

    pub fn take(&self) -> Arc<dyn SpeakerFixture> {
        self.0.lock().unwrap().pop().expect("the pool holds a fixture for each check")
    }
}

impl SpeakerFixture for RtspSpeaker {
    fn talker(&self) -> Arc<dyn Talker> {
        self.talker.clone()
    }

    fn offered(&self) -> Vec<TalkFormat> {
        vec![pcma()]
    }

    fn received(&self) -> Vec<TalkFrame> {
        self.camera
            .packets()
            .into_iter()
            .map(|p| TalkFrame { pts: i64::from(p.timestamp), payload: Bytes::from(p.payload), marker: p.marker })
            .collect()
    }

    fn sessions_open(&self) -> usize {
        self.camera.open()
    }

    fn sessions_started(&self) -> usize {
        self.camera.started()
    }

    fn probes(&self) -> usize {
        self.camera.probes()
    }

    fn stall(&self, stalled: bool) -> bool {
        self.camera.stall(stalled);
        true
    }

    fn hang_next_open(&self) -> bool {
        self.camera.hang_next_setup();
        true
    }

    fn fail_next_open(&self, error: TalkError) -> bool {
        match error {
            TalkError::Busy(_) => {
                self.camera.fail_next_setup(453);
                true
            }
            _ => false,
        }
    }

    fn hang_up(&self) -> bool {
        self.camera.hang_up();
        true
    }
}
