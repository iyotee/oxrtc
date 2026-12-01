//! The clock every sound goes through, on a source that is scripted and a
//! clock that is paused: frames, pacing, stalls, bounds and ends.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

enum Step {
    /// This many bytes of sound (a ramp, so that order can be checked).
    Bytes(usize),
    Sleep(Duration),
    Fail(&'static str),
    Never,
}

struct Scripted {
    steps: VecDeque<Step>,
    next: u8,
    aborted: Arc<AtomicBool>,
    finish: Result<(), PlayError>,
}

impl Scripted {
    fn script(steps: Vec<Step>) -> (Box<dyn PcmSource>, Arc<AtomicBool>) {
        let aborted = Arc::new(AtomicBool::new(false));
        let source = Self { steps: steps.into(), next: 0, aborted: aborted.clone(), finish: Ok(()) };
        (Box::new(source), aborted)
    }
}

impl PcmSource for Scripted {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Bytes>, PlayError>> {
        Box::pin(async move {
            loop {
                match self.steps.pop_front() {
                    None => return Ok(None),
                    Some(Step::Sleep(d)) => tokio::time::sleep(d).await,
                    Some(Step::Fail(why)) => return Err(PlayError::Read(why.into())),
                    Some(Step::Never) => std::future::pending::<()>().await,
                    Some(Step::Bytes(n)) => {
                        let piece: Vec<u8> = (0..n).map(|i| self.next.wrapping_add(i as u8)).collect();
                        self.next = self.next.wrapping_add(n as u8);
                        return Ok(Some(Bytes::from(piece)));
                    }
                }
            }
        })
    }

    fn finish(&mut self) -> BoxFuture<'_, Result<(), PlayError>> {
        let result = self.finish.clone();
        Box::pin(async move { result })
    }

    fn abort(&mut self) -> BoxFuture<'_, ()> {
        self.aborted.store(true, Ordering::SeqCst);
        Box::pin(async {})
    }
}

fn timing() -> Timing {
    Timing {
        rate: 16_000,
        lead: Duration::ZERO,
        start_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(2),
        byte_cap: 10_000_000,
    }
}

type Timed = (Duration, Result<PlayFrame, PlayError>);

/// Runs the source to its end and collects what came, with the time it came.
async fn collect(source: Box<dyn PcmSource>, timing: Timing) -> (Vec<Timed>, Ended) {
    let (tx, mut rx) = mpsc::channel(8);
    let run = tokio::spawn(run(source, Sink::Paced(tx), CancellationToken::new(), timing));
    let start = Instant::now();
    let mut items = Vec::new();
    while let Some(item) = rx.recv().await {
        items.push((start.elapsed(), item));
    }
    (items, run.await.unwrap())
}

fn frames(items: &[Timed]) -> Vec<(Duration, &PlayFrame)> {
    items.iter().filter_map(|(at, item)| item.as_ref().ok().map(|f| (*at, f))).collect()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[tokio::test(start_paused = true)]
async fn a_second_of_sound_is_fifty_frames_of_20_ms_on_the_clock_whatever_the_chunks() {
    // 32000 bytes, as pieces of 700, 3000, 1, 4096...: a source far faster than real time.
    let (source, aborted) = Scripted::script(vec![
        Step::Bytes(700),
        Step::Bytes(3000),
        Step::Bytes(1),
        Step::Bytes(4096),
        Step::Bytes(16_384),
        Step::Bytes(32_000 - 700 - 3000 - 1 - 4096 - 16_384),
    ]);
    let (items, ended) = collect(source, timing()).await;
    let got = frames(&items);
    assert_eq!((got.len(), items.len(), ended), (50, 50, Ended::Done));
    for (i, (at, frame)) in got.iter().enumerate() {
        assert_eq!(frame.pcm.len(), 640, "frame {i}");
        assert_eq!(frame.offset, ms(20 * i as u64), "frame {i}");
        assert_eq!(*at, ms(20 * i as u64), "frame {i} is handed out when its time comes");
    }
    // The bytes are the source's, in order.
    let all: Vec<u8> = got.iter().flat_map(|(_, f)| f.pcm.iter().copied()).collect();
    assert!(all.iter().enumerate().all(|(i, b)| *b == i as u8));
    assert!(!aborted.load(Ordering::SeqCst), "a sound that ended is not aborted");
}

#[tokio::test(start_paused = true)]
async fn the_last_frame_is_the_rest_in_whole_samples() {
    let (source, _) = Scripted::script(vec![Step::Bytes(1001)]);
    let (items, ended) = collect(source, timing()).await;
    let got = frames(&items);
    assert_eq!(ended, Ended::Done);
    assert_eq!(got.iter().map(|(_, f)| f.pcm.len()).collect::<Vec<_>>(), [640, 360], "the odd byte is not a sample");
    assert_eq!(got[1].1.offset, ms(20));
}

#[tokio::test(start_paused = true)]
async fn a_live_source_is_not_delayed() {
    // 20 ms of sound every 20 ms: every frame leaves the moment its sound came.
    let mut steps = Vec::new();
    for _ in 0..25 {
        steps.push(Step::Sleep(ms(20)));
        steps.push(Step::Bytes(640));
    }
    let (source, _) = Scripted::script(steps);
    let (items, _) = collect(source, timing()).await;
    let got = frames(&items);
    assert_eq!(got.len(), 25);
    for (i, (at, _)) in got.iter().enumerate() {
        assert_eq!(*at, ms(20 * (i as u64 + 1)), "frame {i}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_lead_hands_frames_out_that_far_ahead_of_their_time() {
    let (source, _) = Scripted::script(vec![Step::Bytes(32_000)]);
    let (items, _) = collect(source, Timing { lead: ms(100), ..timing() }).await;
    let got = frames(&items);
    assert_eq!(got.len(), 50);
    assert!(got.iter().take(6).all(|(at, _)| *at == Duration::ZERO), "the first 100 ms go at once");
    assert_eq!(got[6].0, ms(20), "then one every 20 ms");
    assert_eq!(got[49].0, ms(20 * 49 - 100));
}

#[tokio::test(start_paused = true)]
async fn after_a_stall_the_sound_is_not_released_in_a_burst_to_catch_up() {
    let (source, _) = Scripted::script(vec![Step::Bytes(6400), Step::Sleep(ms(1500)), Step::Bytes(6400)]);
    let (items, _) = collect(source, timing()).await;
    let got = frames(&items);
    assert_eq!(got.len(), 20);
    assert_eq!(got[9].0, ms(180));
    // The first frame after the stall goes at once, the next ones 20 ms apart.
    assert_eq!(got[10].0, ms(180 + 1500));
    for pair in got.get(10..).unwrap().windows(2) {
        assert_eq!(pair[1].0 - pair[0].0, ms(20));
    }
}

#[tokio::test(start_paused = true)]
async fn a_source_that_gives_nothing_at_all_ends_in_the_start_timeout() {
    let (source, aborted) = Scripted::script(vec![Step::Never]);
    let (items, ended) = collect(source, timing()).await;
    assert_eq!(ended, Ended::Failed);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].0, Duration::from_secs(5));
    assert!(matches!(items[0].1, Err(PlayError::NoSound(d)) if d == Duration::from_secs(5)));
    assert!(aborted.load(Ordering::SeqCst), "the process is killed");
}

#[tokio::test(start_paused = true)]
async fn a_sound_that_stops_coming_ends_in_the_idle_timeout_after_what_came() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(1280), Step::Never]);
    let (items, ended) = collect(source, timing()).await;
    assert_eq!(ended, Ended::Failed);
    assert_eq!(frames(&items).len(), 2);
    assert!(matches!(items.last().unwrap().1, Err(PlayError::Stalled(d)) if d == Duration::from_secs(2)));
    assert!(aborted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn more_sound_than_the_cap_ends_the_run_and_is_not_played() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(2000), Step::Bytes(2000), Step::Bytes(2000)]);
    let (items, ended) = collect(source, Timing { byte_cap: 5000, ..timing() }).await;
    assert_eq!(ended, Ended::Failed);
    assert!(matches!(items.last().unwrap().1, Err(PlayError::TooMuch(5000))), "{:?}", items.last());
    assert!(frames(&items).len() <= 6, "only what was within the cap");
    assert!(aborted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn an_input_with_no_sound_is_said_so_and_an_error_of_the_source_is_given_once() {
    let (source, _) = Scripted::script(vec![]);
    let (items, ended) = collect(source, timing()).await;
    assert_eq!((items.len(), ended), (1, Ended::Failed));
    assert!(matches!(items[0].1, Err(PlayError::NoAudio)));

    let (source, aborted) = Scripted::script(vec![Step::Bytes(640), Step::Fail("the disk went")]);
    let (items, ended) = collect(source, timing()).await;
    assert_eq!(ended, Ended::Failed);
    assert_eq!(frames(&items).len(), 1);
    assert!(matches!(&items.last().unwrap().1, Err(PlayError::Read(why)) if why == "the disk went"));
    assert!(aborted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn a_process_that_failed_after_its_sound_says_how() {
    let mut source =
        Scripted { steps: vec![Step::Bytes(640)].into(), next: 0, aborted: Arc::default(), finish: Ok(()) };
    source.finish = Err(PlayError::Failed("exit status: 1: Invalid data found".into()));
    let (items, ended) = collect(Box::new(source), timing()).await;
    assert_eq!((frames(&items).len(), ended), (1, Ended::Failed));
    assert!(matches!(&items.last().unwrap().1, Err(PlayError::Failed(why)) if why.contains("Invalid data")));
}

#[tokio::test(start_paused = true)]
async fn cancelling_ends_the_run_at_once_and_aborts_the_source() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(32_000)]);
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(8);
    let task = tokio::spawn(run(source, Sink::Paced(tx), cancel.clone(), timing()));
    for _ in 0..5 {
        rx.recv().await.unwrap().unwrap();
    }
    let at = Instant::now();
    cancel.cancel();
    assert_eq!(task.await.unwrap(), Ended::Done);
    assert!(at.elapsed() < ms(20), "no waiting for the next frame");
    assert!(aborted.load(Ordering::SeqCst));
    while rx.recv().await.is_some() {}
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_went_away_ends_the_run_and_aborts_the_source() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(32_000)]);
    let (tx, mut rx) = mpsc::channel(8);
    let task = tokio::spawn(run(source, Sink::Paced(tx), CancellationToken::new(), timing()));
    rx.recv().await.unwrap().unwrap();
    drop(rx);
    assert_eq!(task.await.unwrap(), Ended::Done);
    assert!(aborted.load(Ordering::SeqCst));
}

#[test]
fn the_pacer_follows_its_rate_and_never_overflows() {
    let now = Instant::now();
    let mut pacer = Pacer::new(8000, Duration::ZERO);
    assert_eq!(pacer.due(0, now), now);
    assert_eq!(pacer.due(160, now), now + ms(20));
    assert_eq!(pacer.due(8000, now), now + Duration::from_secs(1));
    // A rate of 0 and a count at the top of the range are held, not divided by or overflowed.
    let mut odd = Pacer::new(0, Duration::MAX);
    let _ = odd.due(u64::MAX, now);
    let _ = odd.due(0, now);
}

/// Reads a ring to its end, with the time each frame was taken.
async fn take(ring: &Ring) -> Vec<Item> {
    let mut items = Vec::new();
    while let Some(item) = ring.pop().await {
        items.push(item);
    }
    items
}

#[tokio::test(start_paused = true)]
async fn a_live_sound_is_handed_out_as_it_is_read_and_a_reader_that_is_behind_loses_the_oldest() {
    // 2 s of sound at once: a probe's backlog. The ring keeps the newest 10 frames (200 ms).
    let (source, aborted) = Scripted::script(vec![Step::Bytes(64_000)]);
    let ring = Arc::new(Ring::new(10));
    let ended = run(source, Sink::Live(ring.clone()), CancellationToken::new(), timing()).await;
    ring.end();
    assert_eq!(ended, Ended::Done);
    let items = take(&ring).await;
    let got: Vec<_> = items.iter().map(|i| i.as_ref().unwrap()).collect();
    assert_eq!(got.len(), 10, "no more than the backlog");
    assert_eq!(got[0].offset, ms(20 * 90), "the newest 200 ms of 2 s");
    assert_eq!(got[9].offset, ms(20 * 99));
    assert_eq!(ring.dropped(), 90);
    assert!(!aborted.load(Ordering::SeqCst));
    // The clock was not waited for: the paused clock did not move.
}

#[tokio::test(start_paused = true)]
async fn a_live_sound_that_is_read_in_time_loses_nothing_and_is_not_delayed() {
    let mut steps = Vec::new();
    for _ in 0..50 {
        steps.push(Step::Sleep(ms(20)));
        steps.push(Step::Bytes(640));
    }
    let (source, _) = Scripted::script(steps);
    let ring = Arc::new(Ring::new(10));
    let reader = {
        let ring = ring.clone();
        tokio::spawn(async move {
            let start = Instant::now();
            let mut at = Vec::new();
            while let Some(item) = ring.pop().await {
                item.unwrap();
                at.push(start.elapsed());
            }
            at
        })
    };
    let ended = run(source, Sink::Live(ring.clone()), CancellationToken::new(), timing()).await;
    ring.end();
    assert_eq!(ended, Ended::Done);
    let at = reader.await.unwrap();
    assert_eq!(at.len(), 50);
    assert_eq!(ring.dropped(), 0);
    for (i, t) in at.iter().enumerate() {
        assert_eq!(*t, ms(20 * (i as u64 + 1)), "frame {i} leaves when its sound is read");
    }
}

#[tokio::test(start_paused = true)]
async fn a_live_sound_that_fails_gives_its_frames_then_its_error_once() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(1280), Step::Fail("gone")]);
    let ring = Arc::new(Ring::new(10));
    assert_eq!(run(source, Sink::Live(ring.clone()), CancellationToken::new(), timing()).await, Ended::Failed);
    ring.end();
    let items = take(&ring).await;
    assert_eq!(items.len(), 3);
    assert!(items[0].is_ok() && items[1].is_ok());
    assert!(matches!(&items[2], Err(PlayError::Read(why)) if why == "gone"));
    assert!(aborted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn a_live_sound_is_cancelled_like_any_other() {
    let (source, aborted) = Scripted::script(vec![Step::Bytes(640), Step::Never]);
    let ring = Arc::new(Ring::new(10));
    let cancel = CancellationToken::new();
    let task = tokio::spawn(run(source, Sink::Live(ring.clone()), cancel.clone(), timing()));
    tokio::time::sleep(ms(100)).await;
    cancel.cancel();
    assert_eq!(task.await.unwrap(), Ended::Done);
    assert!(aborted.load(Ordering::SeqCst));
}

#[test]
fn a_ring_has_a_capacity_of_at_least_one_and_drops_the_oldest() {
    let ring = Ring::new(0);
    let frame = |n: u64| PlayFrame { pcm: Bytes::from_static(&[0, 0]), offset: ms(n) };
    ring.push(frame(1));
    ring.push(frame(2));
    assert_eq!(ring.dropped(), 1);
    assert_eq!(ring.state().frames.front().map(|f| f.offset), Some(ms(2)));
}
