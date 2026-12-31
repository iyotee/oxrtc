//! The `ffmpeg:` source: one FFmpeg process per run, publishing its output
//! back into oxrtc's own RTSP server (go2rtc's `-f rtsp {output}`), or, for
//! Motion JPEG, writing its pictures on its standard output (`pipe.rs`).

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, Declared, FactoryCtx, ProducerSink, SourceDriver, SourceError, SourceFactory,
    SourceSpec, SpecError,
};
use tokio::time::Instant;

use crate::args::{Plan, plan};
use crate::caps::probe::CapsProbe;
use crate::hardware::{Engine, HardwareProbe, Request};
use crate::limiter::Limiter;
use crate::native::{AudioHttp, NativeDriver};
use crate::process::{Launch, Process, Tail, command, drain, spawn_as};
use crate::templates::Templates;
use crate::{FfmpegConfig, PublishTarget};

/// How often a starting run checks whether the publication arrived.
const START_POLL: Duration = Duration::from_millis(50);

/// How long the error output of an exited process is still read.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// How long a killed process is given to be reaped.
const REAP_GRACE: Duration = Duration::from_secs(2);

#[path = "pipe.rs"]
mod pipe;

/// Builds `ffmpeg:` drivers. Every driver it builds shares one process cap.
pub struct FfmpegFactory {
    launch: Launch,
    relay: String,
    start_timeout: Duration,
    templates: Templates,
    limiter: Limiter,
    target: Arc<dyn PublishTarget>,
    caps: Arc<CapsProbe>,
    hardware: HardwareProbe,
    native_audio: bool,
    http: Option<Arc<dyn AudioHttp>>,
}

impl std::fmt::Debug for FfmpegFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfmpegFactory")
            .field("launch", &self.launch)
            .field("relay", &self.relay)
            .finish_non_exhaustive()
    }
}

impl FfmpegFactory {
    /// A factory running `config.bin`, publishing through `target`.
    pub fn new(config: FfmpegConfig, target: Arc<dyn PublishTarget>) -> Self {
        let hardware = HardwareProbe::new(&config);
        Self {
            templates: Templates::new(&config.templates),
            limiter: Limiter::new(config.max_processes),
            launch: Launch::new(&config),
            relay: config.relay,
            start_timeout: config.start_timeout,
            target,
            caps: Arc::default(),
            hardware,
            native_audio: config.native_audio,
            http: None,
        }
    }

    /// What this FFmpeg can do (release, libavformat, encoders, filters, hardware
    /// methods, input devices, protocols), asked at the first use and then
    /// kept; `None` when FFmpeg did not answer (the next call asks again).
    pub async fn caps(&self) -> Option<Arc<crate::Caps>> {
        self.caps.caps(&self.launch).await
    }

    /// The hardware probe `#hardware` asks, the same one `GET /api/ffmpeg/hardware`
    /// answers from (an engine tried once is not tried again by the next route).
    #[must_use]
    pub fn hardware(&self) -> HardwareProbe {
        self.hardware.clone()
    }

    /// FFmpeg processes running now (sources and the audio player) and the cap
    /// (`ffmpeg.max_processes`).
    #[must_use]
    pub fn processes(&self) -> (usize, usize) {
        self.limiter.usage()
    }

    /// Whether a source of this text can be planned: what `GET /api/ffmpeg`
    /// says the web page may offer to build (a form this build does not read
    /// yet is not offered). Plans only: nothing is opened or started.
    #[must_use]
    pub fn reads(&self, source: &str) -> bool {
        SourceSpec::parse(source).ok().is_some_and(|spec| plan(&spec, &self.templates, &self.relay, "probe").is_ok())
    }

    /// The audio player (`play.rs`) of this factory: it starts its FFmpeg
    /// through the same launch and counts it in the same process cap as
    /// the sources', and reads WAV inputs with the same HTTP client.
    #[must_use]
    pub fn audio_player(&self) -> crate::AudioPlayer {
        let player = crate::AudioPlayer::with_launch(self.launch.clone(), self.limiter.clone(), self.native_audio);
        match &self.http {
            Some(http) => player.with_audio_http(http.clone()),
            None => player,
        }
    }

    /// The `flite` speech engine of this FFmpeg (F12C3), its processes
    /// counted in the same cap, its phrases written into `dir`.
    #[must_use]
    pub fn flite_tts(&self, dir: Arc<crate::PrivateDir>) -> crate::FliteTts {
        crate::FliteTts::new(self.launch.clone(), self.limiter.clone(), self.caps.clone(), dir)
    }

    /// The same, reading the WAV inputs of native sound transcodes with
    /// `http` (the webcams' client, which the binary hands over).
    #[must_use]
    pub fn with_audio_http(mut self, http: Arc<dyn AudioHttp>) -> Self {
        self.http = Some(http);
        self
    }
}

impl SourceFactory for FfmpegFactory {
    fn schemes(&self) -> &[&'static str] {
        &["ffmpeg"]
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let plan = plan(spec, &self.templates, &self.relay, ctx.stream_name())?;
        let ffmpeg = Arc::new(FfmpegDriver {
            label: spec.redacted(),
            plan,
            launch: self.launch.clone(),
            start_timeout: self.start_timeout,
            limiter: self.limiter.clone(),
            target: self.target.clone(),
            caps: self.caps.clone(),
            hardware: self.hardware.clone(),
        });
        // An engine the source names is known now; `#hardware` alone is chosen when the run starts.
        let forced = match ffmpeg.plan.hardware() {
            Some((Request::Engine(engine), _)) if ffmpeg.plan.hardware_lacks(engine).is_none() => engine,
            _ => Engine::Software,
        };
        let native = crate::native::plan(spec, &self.templates, &self.relay, ctx.stream_name())
            .filter(|native| self.native_audio && (self.http.is_some() || native.input.is_stream()));
        // A transcode this FFmpeg cannot encode is refused now, naming the
        // encoder, once the probe has been read; a sound the native path
        // transcodes needs none (and falls back to FFmpeg only when it cannot).
        if native.is_none()
            && let Some(caps) = self.caps.get()
            && let Some(missing) = caps.missing_encoder(&ffmpeg.plan.args_for(forced, "", None, caps))
        {
            return Err(missing_encoder(&missing, caps, forced));
        }
        let Some(native) = native else { return Ok(ffmpeg) };
        Ok(Arc::new(NativeDriver {
            label: spec.redacted(),
            plan: native,
            ffmpeg,
            hub: ctx.hub(),
            http: self.http.clone(),
            not_native: std::sync::atomic::AtomicBool::new(false),
        }))
    }
}

pub(crate) struct FfmpegDriver {
    label: String,
    plan: Plan,
    launch: Launch,
    start_timeout: Duration,
    limiter: Limiter,
    target: Arc<dyn PublishTarget>,
    caps: Arc<CapsProbe>,
    hardware: HardwareProbe,
}

impl SourceDriver for FfmpegDriver {
    fn declared(&self) -> Option<Declared> {
        self.plan.declared()
    }

    fn stall_timeout(&self) -> Option<Duration> {
        self.plan.stall_timeout()
    }

    fn start_timeout(&self) -> Option<Duration> {
        Some(self.start_timeout)
    }

    fn local(&self) -> bool {
        self.plan.local()
    }

    fn transcodes(&self) -> bool {
        self.plan.transcodes()
    }

    fn remakes(&self) -> Option<&str> {
        self.plan.remakes()
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            if self.plan.pipes() { self.run_pipe(sink, cancel).await } else { self.run_once(sink, cancel).await }
        })
    }
}

impl FfmpegDriver {
    /// The command line of a run: the flags this FFmpeg's release asks for
    /// ([`Caps`](crate::Caps)), and a run refused, naming it, when the plan
    /// names an encoder this FFmpeg lacks. With it, how this run is started:
    /// the sandbox opened for the source's files and devices and, on an
    /// engine, for the GPU.
    pub(crate) async fn arguments(
        &self,
        output: &str,
        credential: Option<&(String, String)>,
    ) -> Result<(Vec<String>, Launch), SourceError> {
        let caps = self.caps.caps(&self.launch).await.unwrap_or_default();
        let engine = self.engine().await;
        let args = self.plan.args_for(engine, output, credential.map(|(u, p)| (u.as_str(), p.as_str())), &caps);
        match caps.missing_encoder(&args) {
            Some(missing) => Err(SourceError::Unsupported(missing_encoder_text(&missing, &caps, engine))),
            None => Ok((args, self.launch.allowing(&self.plan.reads(), self.plan.devices()).for_engine(engine))),
        }
    }

    /// The engine this run encodes with (`#hardware`, F16 FFHW3): the one the
    /// source names, or for `#hardware` alone the first of this machine's order
    /// whose probe worked for the codec ([`HardwareProbe::auto_engine`]);
    /// [`Engine::Software`] when the source asks for none, when none worked, or
    /// when the engine has no template for one of its codecs (go2rtc writes an
    /// empty encoder line there).
    async fn engine(&self) -> Engine {
        let Some((request, codec)) = self.plan.hardware() else { return Engine::Software };
        let engine = match request {
            Request::Engine(engine) => engine,
            Request::Auto => self.hardware.auto_engine(codec).await,
        };
        if engine == Engine::Software {
            tracing::info!(source = %self.label, "#hardware: no engine of this machine encodes {codec}: software");
        } else if let Some(lacking) = self.plan.hardware_lacks(engine) {
            tracing::info!(source = %self.label, "#hardware={engine} has no {lacking} encoder: software");
            return Engine::Software;
        }
        engine
    }

    pub(crate) async fn run_once(&self, sink: ProducerSink, cancel: CancellationToken) -> Result<(), SourceError> {
        let _permit = self.limiter.try_acquire()?;
        // The lease lives as long as the run: dropping it ends the publication.
        let lease = self.target.lease(sink.clone());
        let credential = lease.read_credential();
        let (args, launch) = self.arguments(&lease.url(), credential.as_ref()).await?;
        // A file swapped for a link since the source was built is caught here.
        self.plan.recheck().map_err(|e| SourceError::Unsupported(format!("ffmpeg: {e}")))?;
        tracing::debug!(source = %self.label, "ffmpeg: starting");
        // Dropping `process` (the run cancelled or dropped by the core) kills
        // FFmpeg and whatever it started.
        let mut process = spawn_as("source", command(&launch, &args, Stdio::null(), Stdio::null()), &launch.bin)
            .await
            .map_err(|e| SourceError::Unreachable(format!("ffmpeg: {e}")))?;
        let tail = Tail::default();
        let stderr = process.child.stderr.take();
        let label = self.label.clone();
        let drain_tail = tail.clone();
        let drained = async move {
            if let Some(stderr) = stderr {
                drain(stderr, drain_tail, &label).await;
            }
        };
        tokio::pin!(drained);
        let mut drain_done = false;

        let deadline = Instant::now() + self.start_timeout;
        let mut started = false;
        let mut poll = tokio::time::interval(START_POLL);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    stop(&mut process).await;
                    return Ok(());
                }
                status = process.child.wait() => {
                    // The last lines say why: let them arrive.
                    if !drain_done {
                        let _ = tokio::time::timeout(LAST_WORDS, &mut drained).await;
                    }
                    return Err(exited(status, &tail));
                }
                () = &mut drained, if !drain_done => drain_done = true,
                _ = poll.tick(), if !started => {
                    if sink.tracks().is_some() {
                        started = true;
                        tracing::debug!(source = %self.label, "ffmpeg: publishing");
                    } else if Instant::now() >= deadline {
                        stop(&mut process).await;
                        let why = tail.joined().map(|l| format!(" ({l})")).unwrap_or_default();
                        return Err(SourceError::Unreachable(format!(
                            "ffmpeg: no publication within {:?}{why}",
                            self.start_timeout
                        )));
                    }
                }
            }
        }
    }
}

/// Kills the process and what it started, and reaps it, briefly.
async fn stop(process: &mut Process) {
    process.kill();
    let _ = tokio::time::timeout(REAP_GRACE, process.child.wait()).await;
}

/// Why a run ended when FFmpeg exited by itself.
fn exited(status: std::io::Result<std::process::ExitStatus>, tail: &Tail) -> SourceError {
    let status = match status {
        Ok(status) => status.to_string(),
        Err(error) => error.to_string(),
    };
    let joined = tail.joined();
    let why = joined.as_deref().map(|l| format!(": {l}")).unwrap_or_default();
    let text = format!("ffmpeg exited ({status}){why}");
    if joined.as_deref().is_some_and(declined_by_input) {
        SourceError::Declined(text)
    } else {
        SourceError::Unreachable(text)
    }
}

/// Whether FFmpeg's last words say its input answered with a client error:
/// `Server returned 404 Not Found`, `Server returned 4XX Client Error, but not
/// one of 40{0,1,3,4}` (a 415 of openIVR's sound de-duplicator, a 455 of an
/// RTSP server asked to play a track the stream has not). A 5XX is left out:
/// a relay answers 503 while its camera is still starting, and that one is
/// worth asking again soon.
fn declined_by_input(tail: &str) -> bool {
    tail.contains("Server returned 4")
}

/// Why a source is refused: the encoder it needs is not in this FFmpeg.
fn missing_encoder_text(encoder: &str, caps: &crate::Caps, engine: Engine) -> String {
    let built = caps.version.as_deref().map_or_else(|| "this FFmpeg".to_owned(), |v| format!("FFmpeg {v}"));
    if engine == Engine::Software {
        format!("ffmpeg: this source needs the encoder {encoder}, which {built} was not built with")
    } else {
        format!("ffmpeg: #hardware={engine} needs the encoder {encoder}, which {built} was not built with")
    }
}

fn missing_encoder(encoder: &str, caps: &crate::Caps, engine: Engine) -> SpecError {
    SpecError::Invalid(missing_encoder_text(encoder, caps, engine))
}

#[cfg(test)]
#[path = "driver_caps_tests.rs"]
mod caps_tests;
