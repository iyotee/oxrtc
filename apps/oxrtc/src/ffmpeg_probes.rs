//! What `GET /api/ffmpeg*` asks of the binary (F16 FFAPI1, FFAPI2): the
//! hardware probe and the capability probe of `oxrtc-ffmpeg`, the walk of the
//! media roots, and the file's access policy, behind [`FfmpegProbes`].

use std::path::PathBuf;
use std::sync::Arc;

use oxrtc_api::{
    FfmpegAllow, FfmpegFilters, FfmpegInputs, FfmpegProbes, FfmpegProcesses, FfmpegSummary, Listing, ProbeError,
};
use oxrtc_core::BoxFuture;
use oxrtc_ffmpeg::hardware::{HardwareProbe, ProbeRow};
use oxrtc_ffmpeg::{AccessPolicy, Caps, FfmpegFactory, list_media_files};

/// The encoders `GET /api/ffmpeg` names when FFmpeg has them: the ones a
/// `#video=` or `#audio=` source, a hardware engine or the native sound path
/// may ask for (the full list of FFmpeg's is 200 lines of noise).
const ENCODERS: &[&str] = &[
    "libx264",
    "libx265",
    "libopenh264",
    "h264_nvenc",
    "hevc_nvenc",
    "av1_nvenc",
    "h264_qsv",
    "hevc_qsv",
    "mjpeg_qsv",
    "h264_amf",
    "hevc_amf",
    "h264_mf",
    "hevc_mf",
    "h264_vaapi",
    "hevc_vaapi",
    "mjpeg_vaapi",
    "h264_v4l2m2m",
    "h264_videotoolbox",
    "hevc_videotoolbox",
    "h264_rkmpp",
    "hevc_rkmpp",
    "mjpeg",
    "libopus",
    "opus",
    "aac",
    "libmp3lame",
    "pcm_alaw",
    "pcm_mulaw",
];

/// The test pattern the web page builds, and the same with its clock.
const PATTERN: &str = "ffmpeg:virtual?video=testsrc&size=640x360&rate=10#video=h264";
const CLOCK: &str = "#drawtext=x=10:y=10:fontsize=24:fontcolor=white";

/// Which of those inputs this build reads (`reads` plans a source): a file
/// is asked as one under the first root, the form `/api/ffmpeg/files` writes.
fn inputs(reads: impl Fn(&str) -> bool, roots: &[PathBuf]) -> FfmpegInputs {
    let file = roots.first().map(|root| format!("ffmpeg:{}/probe.mp4", root.to_string_lossy().replace('\\', "/")));
    FfmpegInputs {
        files: file.is_some_and(|source| reads(&source)),
        test_pattern: reads(PATTERN),
        drawtext: reads(&format!("{PATTERN}{CLOCK}")),
    }
}

/// The binary's FFmpeg probes.
pub struct Probes {
    factory: Arc<FfmpegFactory>,
    hardware: HardwareProbe,
    policy: AccessPolicy,
}

impl Probes {
    /// The probes of `factory`'s FFmpeg under `policy`.
    #[must_use]
    pub fn new(factory: Arc<FfmpegFactory>, hardware: HardwareProbe, policy: AccessPolicy) -> Self {
        Self { factory, hardware, policy }
    }
}

/// One row of the encoder table as go2rtc words it (`name` is `OK` or
/// `ERROR`, `url` the source that asks for it), with oxrtc's `info`: the
/// encoder tried and why it failed, or how long the second of video took.
fn hardware_row(row: &ProbeRow) -> Listing {
    let info = match (&row.why, row.ok) {
        (Some(why), false) => format!("{}: {why}", row.encoder),
        (None, true) => format!("{}, {} ms", row.encoder, row.ms),
        _ => row.encoder.to_owned(),
    };
    Listing { name: row.status().to_owned(), info, url: row.url() }
}

/// What this FFmpeg is, from what its probe read.
fn summary(caps: Option<&Caps>, policy: &AccessPolicy, processes: (usize, usize)) -> FfmpegSummary {
    let (running, max) = processes;
    let allow = FfmpegAllow {
        files: policy.files.len(),
        devices: policy.devices,
        screen: policy.screen,
        listen: policy.listen,
    };
    let processes = FfmpegProcesses { running, max };
    let Some(caps) = caps else {
        return FfmpegSummary { allow, processes, hardware: "off".to_owned(), ..FfmpegSummary::default() };
    };
    FfmpegSummary {
        version: caps.version.clone(),
        libavformat: caps.libavformat.map(|(major, minor)| format!("{major}.{minor}")),
        encoders: ENCODERS.iter().filter(|name| caps.has_encoder(name)).map(|name| (*name).to_owned()).collect(),
        filters: FfmpegFilters {
            drawtext: caps.has_filter("drawtext"),
            flite: caps.has_filter("flite"),
            lavfi: caps.has_indev("lavfi"),
        },
        indevs: caps.indevs.iter().cloned().collect(),
        allow,
        processes,
        hardware: "off".to_owned(),
        inputs: FfmpegInputs::default(),
    }
}

impl FfmpegProbes for Probes {
    fn devices(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        let allowed = self.policy.devices;
        Box::pin(async move {
            if !allowed {
                return Err(ProbeError::Disabled("ffmpeg.allow_devices: true"));
            }
            // The enumeration of cameras and microphones is F16 FFIN6 and FFIN7's.
            Ok(Vec::new())
        })
    }

    fn hardware(&self, refresh: bool) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        let probe = self.hardware.clone();
        Box::pin(async move { Ok(probe.rows(refresh).await.iter().map(hardware_row).collect()) })
    }

    fn files(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        let roots = self.policy.files.clone();
        Box::pin(async move {
            if roots.is_empty() {
                return Err(ProbeError::Disabled("ffmpeg.allow_files"));
            }
            let files = tokio::task::spawn_blocking(move || list_media_files(&roots))
                .await
                .map_err(|e| ProbeError::Internal(format!("the walk of the media roots failed: {e}")))?;
            Ok(files.into_iter().map(|f| Listing { name: f.name, info: f.info, url: f.url }).collect())
        })
    }

    fn summary(&self) -> BoxFuture<'static, FfmpegSummary> {
        let factory = self.factory.clone();
        let policy = self.policy.clone();
        Box::pin(async move {
            let caps = factory.caps().await;
            let summary = summary(caps.as_deref(), &policy, factory.processes());
            let mut inputs = inputs(|source| factory.reads(source), &policy.files);
            inputs.drawtext &= summary.filters.drawtext;
            FfmpegSummary { inputs, ..summary }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> Caps {
        let mut caps = Caps { version: Some("8.0.1-essentials".into()), libavformat: Some((62, 3)), ..Caps::default() };
        for encoder in ["libx264", "h264_nvenc", "mjpeg", "some_rare_encoder"] {
            caps.encoders.insert(encoder.to_owned());
        }
        caps.filters.insert("drawtext".to_owned());
        caps.indevs.insert("lavfi".to_owned());
        caps.indevs.insert("dshow".to_owned());
        caps
    }

    #[test]
    fn the_summary_names_the_relevant_encoders_the_filters_and_the_policy() {
        let policy = AccessPolicy {
            files: vec![PathBuf::from("/media"), PathBuf::from("/more")],
            devices: true,
            screen: true,
            ..AccessPolicy::default()
        };
        let summary = summary(Some(&caps()), &policy, (3, 64));
        assert_eq!(summary.version.as_deref(), Some("8.0.1-essentials"));
        assert_eq!(summary.libavformat.as_deref(), Some("62.3"));
        assert_eq!(
            summary.encoders,
            ["libx264", "h264_nvenc", "mjpeg"],
            "in the table's order, none that it does not name"
        );
        assert!(summary.filters.drawtext && summary.filters.lavfi && !summary.filters.flite);
        assert_eq!(summary.indevs, ["dshow", "lavfi"]);
        assert_eq!(summary.allow, FfmpegAllow { files: 2, devices: true, screen: true, listen: false });
        assert_eq!(summary.processes, FfmpegProcesses { running: 3, max: 64 });
        assert_eq!(summary.hardware, "off");
    }

    #[test]
    fn the_inputs_are_those_the_planner_takes_and_a_file_is_asked_under_the_first_root() {
        let asked = std::cell::RefCell::new(Vec::new());
        let all = inputs(
            |source| {
                asked.borrow_mut().push(source.to_owned());
                true
            },
            &[PathBuf::from("C:\\media"), PathBuf::from("/more")],
        );
        assert_eq!(all, FfmpegInputs { files: true, test_pattern: true, drawtext: true });
        let asked = asked.into_inner();
        assert_eq!(asked[0], "ffmpeg:C:/media/probe.mp4");
        assert!(asked[2].starts_with(PATTERN) && asked[2].ends_with(CLOCK), "{asked:?}");
        assert_eq!(inputs(|_| false, &[PathBuf::from("/media")]), FfmpegInputs::default());
        assert!(!inputs(|_| true, &[]).files, "no root, no file source");
    }

    #[test]
    fn an_ffmpeg_that_did_not_answer_still_reports_the_policy_and_the_cap() {
        let summary = summary(None, &AccessPolicy::default(), (0, 64));
        assert_eq!(summary.version, None);
        assert!(summary.encoders.is_empty() && summary.indevs.is_empty());
        assert_eq!(summary.processes.max, 64);
    }

    #[test]
    fn a_hardware_row_is_go2rtcs_name_and_url_with_the_encoder_in_the_info() {
        use oxrtc_ffmpeg::hardware::{Codec, Engine};
        let row = |ok: bool, why: Option<&str>| ProbeRow {
            engine: Engine::Cuda,
            codec: Codec::H264,
            encoder: "h264_nvenc",
            ok,
            why: why.map(str::to_owned),
            ms: 312,
            timed_out: false,
        };
        let ok = hardware_row(&row(true, None));
        assert_eq!((ok.name.as_str(), ok.url.as_str()), ("OK", "ffmpeg:...#video=h264#hardware=cuda"));
        assert_eq!(ok.info, "h264_nvenc, 312 ms");
        let bad = hardware_row(&row(false, Some("Cannot load nvcuda.dll")));
        assert_eq!(bad.name, "ERROR");
        assert_eq!(bad.info, "h264_nvenc: Cannot load nvcuda.dll");
    }
}
