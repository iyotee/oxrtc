use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::real_ffmpeg;
use super::super::run::run_process;
use super::*;
use crate::process::Launch;
use oxrtc_core::BoxFuture;

/// An FFmpeg that says yes to the encoders it is given, after `delay`, and
/// counts what it was asked.
#[derive(Default)]
struct Fake {
    works: HashSet<&'static str>,
    listing: Option<BTreeSet<String>>,
    delay: Duration,
    runs: AtomicUsize,
    listings: AtomicUsize,
    running: AtomicUsize,
    most: AtomicUsize,
    asked: std::sync::Mutex<Vec<Vec<String>>>,
}

/// Counts a probe as running until it ends or is dropped.
struct Running<'a>(&'a AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runner for Arc<Fake> {
    fn run(&self, _: Engine, args: Vec<String>, _limit: Duration) -> BoxFuture<'_, Outcome> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            let _running = Running(&self.running);
            self.most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            let encoder =
                args.iter().position(|a| a == "-c").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
            self.asked.lock().unwrap().push(args);
            if self.works.contains(encoder.as_str()) {
                Outcome::OK
            } else {
                Outcome::failed(format!("Unknown encoder '{encoder}'"))
            }
        })
    }

    fn encoders(&self, _limit: Duration) -> BoxFuture<'_, Option<BTreeSet<String>>> {
        Box::pin(async move {
            self.listings.fetch_add(1, Ordering::SeqCst);
            self.listing.clone()
        })
    }
}

fn probe_of(fake: Fake, platform: Platform, ttl: Duration) -> (HardwareProbe, Arc<Fake>) {
    let fake = Arc::new(fake);
    (HardwareProbe::with_runner(Box::new(Arc::clone(&fake)), platform, ttl, Duration::from_secs(10)), fake)
}

fn hour() -> Duration {
    Duration::from_secs(3600)
}

fn works(encoders: &[&'static str]) -> Fake {
    Fake { works: encoders.iter().copied().collect(), ..Fake::default() }
}

#[tokio::test]
async fn every_row_of_the_platform_is_answered_in_go2rtcs_order() {
    let (probe, fake) = probe_of(works(&["h264_nvenc", "hevc_nvenc", "h264_mf"]), Platform::Windows, hour());
    let rows = probe.rows(false).await;
    let table = Platform::Windows.probes();
    assert_eq!(rows.len(), table.len());
    for (row, expected) in rows.iter().zip(table) {
        assert_eq!((row.engine, row.codec, row.encoder), (expected.engine, expected.codec, expected.encoder));
        let should = ["h264_nvenc", "hevc_nvenc", "h264_mf"].contains(&row.encoder);
        assert_eq!(row.ok, should, "{row:?}");
        assert_eq!(row.status(), if row.ok { "OK" } else { "ERROR" });
        assert_eq!(row.why.is_some(), !row.ok, "{row:?}");
    }
    // go2rtc's answer for this PC: dxva2 h264, h265, mjpeg ERROR, cuda h264, h265 OK.
    let first: Vec<&str> = rows.iter().take(5).map(ProbeRow::status).collect();
    assert_eq!(first, ["ERROR", "ERROR", "ERROR", "OK", "OK"]);
    assert_eq!(rows[3].url(), "ffmpeg:...#video=h264#hardware=cuda");
    assert_eq!(rows[0].url(), "ffmpeg:...#video=h264#hardware=dxva2");
    assert_eq!(fake.runs.load(Ordering::SeqCst), table.len(), "one process per row");
    // The probes the fake was asked are the table's argument vectors.
    let asked = fake.asked.lock().unwrap();
    assert!(asked.contains(&table[3].args()));
}

#[tokio::test]
async fn the_first_engine_of_the_order_that_worked_is_the_automatic_one() {
    let cases: [(Platform, &[&str], Codec, Engine); 8] = [
        (Platform::Windows, &["h264_nvenc", "h264_qsv"], Codec::H264, Engine::Cuda),
        // The Intel row named dxva2 comes before oxrtc's qsv.
        (Platform::Windows, &["hevc_qsv", "hevc_mf"], Codec::H265, Engine::Dxva2),
        (Platform::Windows, &["h264_mf"], Codec::H264, Engine::Mf),
        // H.265 is chosen where go2rtc's "temporary disable probe for H265" skips it.
        (Platform::LinuxX86, &["hevc_nvenc", "hevc_vaapi"], Codec::H265, Engine::Cuda),
        // NVENC has no Motion JPEG encoder: VA-API gets it.
        (Platform::LinuxX86, &["h264_nvenc", "mjpeg_vaapi"], Codec::Mjpeg, Engine::Vaapi),
        (Platform::LinuxArm, &["h264_rkmpp", "h264_v4l2m2m"], Codec::H264, Engine::V4l2m2m),
        (Platform::MacOs, &["hevc_videotoolbox"], Codec::H265, Engine::VideoToolbox),
        (Platform::LinuxX86, &[], Codec::H264, Engine::Software),
    ];
    for (platform, working, codec, expected) in cases {
        let (probe, _) = probe_of(works(working), platform, hour());
        assert_eq!(probe.auto_engine(codec).await, expected, "{platform:?} {working:?} {codec}");
    }
    // A platform with no probe is software.
    let (probe, fake) = probe_of(works(&[]), Platform::Other, hour());
    assert_eq!(probe.auto_engine(Codec::H264).await, Engine::Software);
    assert!(probe.rows(false).await.is_empty());
    assert_eq!(fake.listings.load(Ordering::SeqCst) + fake.runs.load(Ordering::SeqCst), 0);
}

/// The viewer who asks for `#hardware` waits for the answer: it tries the
/// engines this codec needs in the platform's order and stops at the first
/// that works, instead of the whole table (F16 FFHW3: on a busy PC the table
/// outlasted the start timeout and the first DESCRIBE was a 503).
#[tokio::test]
async fn the_automatic_engine_stops_at_the_first_probe_that_works() {
    let (probe, fake) = probe_of(works(&["h264_nvenc", "hevc_nvenc"]), Platform::Windows, hour());
    assert_eq!(probe.auto_engine(Codec::H264).await, Engine::Cuda);
    assert_eq!(fake.runs.load(Ordering::SeqCst), 1, "the first engine of the order answered");
    // Remembered for the codec; another codec is tried on its own.
    assert_eq!(probe.auto_engine(Codec::H264).await, Engine::Cuda);
    assert_eq!(fake.runs.load(Ordering::SeqCst), 1);
    assert_eq!(probe.auto_engine(Codec::H265).await, Engine::Cuda);
    assert_eq!(fake.runs.load(Ordering::SeqCst), 2);
    // No engine works: every probe of the codec was tried, none of the others.
    let (none, fake) = probe_of(works(&[]), Platform::Windows, hour());
    assert_eq!(none.auto_engine(Codec::H264).await, Engine::Software);
    let of_the_codec = Platform::Windows.probes().iter().filter(|p| p.codec == Codec::H264).count();
    assert!(fake.runs.load(Ordering::SeqCst) <= of_the_codec, "{} runs", fake.runs.load(Ordering::SeqCst));
    // A listing that lacks the encoder answers without a process.
    let listing: BTreeSet<String> = ["libx264"].map(String::from).into();
    let (lacking, fake) =
        probe_of(Fake { listing: Some(listing), ..works(&["h264_nvenc"]) }, Platform::Windows, hour());
    assert_eq!(lacking.auto_engine(Codec::H264).await, Engine::Software);
    assert_eq!(fake.runs.load(Ordering::SeqCst), 0);
    // The whole table, once asked for, answers the next pick with no more runs.
    let (table, fake) = probe_of(works(&["h264_nvenc"]), Platform::Windows, hour());
    table.rows(false).await;
    let runs = fake.runs.load(Ordering::SeqCst);
    assert_eq!(table.auto_engine(Codec::H264).await, Engine::Cuda);
    assert_eq!(fake.runs.load(Ordering::SeqCst), runs);
}

#[tokio::test]
async fn a_row_is_found_by_engine_and_codec() {
    let (probe, _) = probe_of(works(&["h264_nvenc"]), Platform::LinuxX86, hour());
    let row = probe.row(Engine::Cuda, Codec::H264).await.unwrap();
    assert!(row.ok);
    assert!(!probe.row(Engine::Cuda, Codec::H265).await.unwrap().ok);
    assert!(probe.row(Engine::Cuda, Codec::Mjpeg).await.is_none(), "NVENC has no Motion JPEG row");
    assert!(probe.row(Engine::Software, Codec::H264).await.is_none());
}

#[tokio::test]
async fn no_more_than_two_probes_run_at_once() {
    let fake = Fake { delay: Duration::from_millis(40), ..works(&[]) };
    let (probe, fake) = probe_of(fake, Platform::Windows, hour());
    probe.rows(false).await;
    assert_eq!(fake.most.load(Ordering::SeqCst), PARALLEL);
    assert_eq!(fake.running.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_answer_is_kept_until_it_expires_or_is_refreshed() {
    let (probe, fake) = probe_of(works(&["h264_nvenc"]), Platform::LinuxX86, hour());
    let first = probe.rows(false).await;
    let runs = fake.runs.load(Ordering::SeqCst);
    assert_eq!(runs, Platform::LinuxX86.probes().len());
    let again = probe.rows(false).await;
    probe.auto_engine(Codec::H264).await;
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(fake.runs.load(Ordering::SeqCst), runs, "asked again within the five minutes");
    let refreshed = probe.rows(true).await;
    assert!(!Arc::ptr_eq(&first, &refreshed));
    assert_eq!(fake.runs.load(Ordering::SeqCst), 2 * runs);
    assert_eq!(fake.listings.load(Ordering::SeqCst), 2);

    // A short life: the next call probes again.
    let (short, fake) = probe_of(works(&[]), Platform::MacOs, Duration::from_millis(30));
    short.rows(false).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    short.rows(false).await;
    assert_eq!(fake.runs.load(Ordering::SeqCst), 2 * Platform::MacOs.probes().len());
}

#[tokio::test]
async fn callers_that_arrive_together_share_one_probe() {
    let fake = Fake { delay: Duration::from_millis(30), ..works(&["h264_nvenc"]) };
    let (probe, fake) = probe_of(fake, Platform::LinuxX86, hour());
    let mut tasks = JoinSet::new();
    for i in 0..8 {
        let probe = probe.clone();
        // Half of them ask for a refresh: it joins the probe in flight.
        tasks.spawn(async move { probe.rows(i % 2 == 1).await });
    }
    let mut answers = Vec::new();
    while let Some(done) = tasks.join_next().await {
        answers.push(done.unwrap());
    }
    assert_eq!(fake.runs.load(Ordering::SeqCst), Platform::LinuxX86.probes().len());
    assert_eq!(fake.listings.load(Ordering::SeqCst), 1);
    assert!(answers.windows(2).all(|pair| Arc::ptr_eq(&pair[0], &pair[1])));
}

#[tokio::test]
async fn an_encoder_the_build_lacks_is_answered_without_a_process() {
    let listing: BTreeSet<String> = ["libx264", "h264_nvenc", "mjpeg"].map(String::from).into();
    let fake = Fake { listing: Some(listing), ..works(&["h264_nvenc", "hevc_nvenc", "h264_vaapi"]) };
    let (probe, fake) = probe_of(fake, Platform::LinuxX86, hour());
    let rows = probe.rows(false).await;
    // Only h264_nvenc is in the listing, so only it is run (and works): the
    // fake would have said yes to the other two.
    assert_eq!(fake.runs.load(Ordering::SeqCst), 1);
    let ok: Vec<&str> = rows.iter().filter(|r| r.ok).map(|r| r.encoder).collect();
    assert_eq!(ok, ["h264_nvenc"]);
    let lacking = rows.iter().find(|r| r.encoder == "hevc_nvenc").unwrap();
    assert_eq!(lacking.why.as_deref(), Some("encoder hevc_nvenc is not in this FFmpeg"));
    assert_eq!(lacking.ms, 0);
}

#[tokio::test]
async fn a_listing_that_cannot_be_read_does_not_stop_the_probes() {
    // `None`: the listing failed; every row is tried.
    let (probe, fake) = probe_of(works(&["h264_videotoolbox"]), Platform::MacOs, hour());
    let rows = probe.rows(false).await;
    assert_eq!(fake.runs.load(Ordering::SeqCst), 2);
    assert_eq!(rows.iter().filter(|row| row.ok).count(), 1);
}

#[tokio::test]
async fn a_cancelled_probe_leaves_nothing_behind() {
    let fake = Fake { delay: Duration::from_secs(30), ..works(&[]) };
    let (probe, fake) = probe_of(fake, Platform::LinuxX86, hour());
    let waited = tokio::time::timeout(Duration::from_millis(100), probe.rows(false)).await;
    assert!(waited.is_err());
    // The tasks were aborted with the caller; no answer was kept.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fake.running.load(Ordering::SeqCst), 0);
    let again = tokio::time::timeout(Duration::from_millis(100), probe.rows(false)).await;
    assert!(again.is_err(), "nothing was cached from a probe that never finished");
}

#[tokio::test]
async fn a_program_that_is_not_there_says_so() {
    let config = FfmpegConfig { bin: "/nonexistent/oxrtc-no-ffmpeg".into(), ..FfmpegConfig::default() };
    let outcome = run_process(&Launch::new(&config), &["-version".to_owned()], Duration::from_secs(5)).await;
    assert!(!outcome.ok);
    assert!(outcome.why.unwrap().starts_with("cannot start "));
    let probe = HardwareProbe::new(&config);
    let rows = probe.rows(false).await;
    assert!(rows.iter().all(|row| !row.ok && row.why.is_some()), "{rows:?}");
    assert_eq!(probe.auto_engine(Codec::H264).await, Engine::Software);
}

/// The whole table on this machine: every row is answered, a failure says
/// why, and the verdicts agree with the listing (an encoder not in the build
/// is never OK).
#[tokio::test]
async fn the_real_ffmpeg_fills_the_whole_table() {
    let Some(bin) = real_ffmpeg() else { return };
    let config = FfmpegConfig { bin, ..FfmpegConfig::default() };
    let probe = HardwareProbe::new(&config);
    let started = Instant::now();
    let rows = probe.rows(false).await;
    assert_eq!(rows.len(), probe.platform().probes().len());
    for row in rows.iter() {
        assert_eq!(row.ok, row.why.is_none(), "{row:?}");
        assert!(row.why.as_deref().is_none_or(|why| !why.is_empty() && why.len() <= WHY_BYTES), "{row:?}");
    }
    eprintln!("probe of this machine took {:?}", started.elapsed());
    for row in rows.iter() {
        eprintln!(
            "{:>12} {:<6} {:<5} {:>5} ms  {}",
            row.engine,
            row.codec,
            row.status(),
            row.ms,
            row.why.as_deref().unwrap_or("")
        );
    }
    assert!(started.elapsed() < Duration::from_secs(300));
}

#[test]
fn a_probe_that_was_killed_is_asked_again_soon() {
    let row = |timed_out: bool| ProbeRow {
        engine: Engine::Cuda,
        codec: Codec::H264,
        encoder: "h264_nvenc",
        ok: false,
        why: Some("no answer".into()),
        ms: 1,
        timed_out,
    };
    let aged = |rows: Vec<ProbeRow>, seconds: u64| Cached {
        at: Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap(),
        rows: Arc::from(rows),
    };
    assert!(aged(vec![row(true)], 1).fresh(TTL));
    assert!(!aged(vec![row(false), row(true)], RETRY.as_secs() + 1).fresh(TTL), "a busy machine is not a verdict");
    assert!(aged(vec![row(false)], RETRY.as_secs() + 1).fresh(TTL));
    assert!(!aged(vec![row(false)], TTL.as_secs() + 1).fresh(TTL));
    // A short life stays short.
    assert!(!aged(vec![row(true)], 2).fresh(Duration::from_secs(1)));
}

/// A source's run is ended at its start timeout while the probe still runs:
/// the probe goes on, and the next attempt reads its answer.
#[tokio::test]
async fn a_run_ended_while_probing_leaves_the_answer_to_the_next() {
    let fake = Fake { delay: Duration::from_millis(300), ..works(&["h264_nvenc"]) };
    let (probe, fake) = probe_of(fake, Platform::LinuxX86, hour());
    let ended = tokio::time::timeout(Duration::from_millis(50), probe.auto_engine(Codec::H264)).await;
    assert!(ended.is_err(), "the run was ended first: {ended:?}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(probe.auto_engine(Codec::H264).await, Engine::Cuda);
    assert_eq!(fake.runs.load(Ordering::SeqCst), 1, "probed once");
}

/// `GET /api/ffmpeg/hardware` probing the whole table does not hold up a
/// source that starts meanwhile.
#[tokio::test]
async fn the_automatic_engine_does_not_wait_for_a_table_being_probed() {
    let fake = Fake { delay: Duration::from_millis(500), ..works(&["h264_nvenc"]) };
    let (probe, _) = probe_of(fake, Platform::Windows, hour());
    let other = probe.clone();
    let table = tokio::spawn(async move { other.rows(true).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The table takes six rounds of 500 ms; the pick takes one.
    let picked = tokio::time::timeout(Duration::from_millis(1500), probe.auto_engine(Codec::H264)).await;
    assert_eq!(picked, Ok(Engine::Cuda));
    table.await.unwrap();
}
