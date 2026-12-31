//! The `pprof` backend of the native sampler (Linux and macOS, feature
//! `sampler`). Nothing outside `native.rs` calls this module.
//!
//! `pprof` installs a `SIGPROF` handler and an interval timer that counts
//! the CPU time of the process, so every thread that runs is sampled in
//! proportion to the CPU it uses, and a parked one costs nothing. The
//! `unsafe` lives in that crate; this one stays `forbid(unsafe_code)`.
//!
//! The profiler is owned by one thread of its own (`oxrtc-sampler`): the
//! guard is never held across an `.await`, and the lookup of function names,
//! which is the slow part, runs there and not on a runtime worker.

use std::sync::mpsc;
use std::thread::JoinHandle;

use pprof::{Frames, ProfilerGuardBuilder};

use crate::native::{Running, SamplerError, Stack};

/// The marker a test looks for in a built binary: a build without the
/// feature carries none of this module, hence none of `pprof`.
pub const BACKEND_MARKER: &str = "oxrtc-diag native sampler backend: pprof";

/// Libraries whose frames the signal handler must not unwind through: the
/// ones `pprof` documents as able to deadlock or crash it.
const BLOCKLIST: [&str; 4] = ["libc", "libgcc", "pthread", "vdso"];

enum Order {
    Report,
    Discard,
}

struct Sampler {
    order: mpsc::Sender<Order>,
    done: mpsc::Receiver<Result<Vec<Stack>, String>>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn start(hz: u32) -> Result<Box<dyn Running>, SamplerError> {
    let (order, orders) = mpsc::channel::<Order>();
    let (ready_tx, ready) = mpsc::sync_channel::<Result<(), String>>(1);
    let (done_tx, done) = mpsc::sync_channel::<Result<Vec<Stack>, String>>(1);
    let frequency = i32::try_from(hz).map_err(|_| SamplerError::Rate)?;
    tracing::info!(backend = BACKEND_MARKER, hz, "native sampler: starting");
    let thread = std::thread::Builder::new()
        .name("oxrtc-sampler".into())
        .spawn(move || run(frequency, &orders, &ready_tx, &done_tx))
        .map_err(|e| SamplerError::Backend(e.to_string()))?;
    match ready.recv() {
        Ok(Ok(())) => Ok(Box::new(Sampler { order, done, thread: Some(thread) })),
        Ok(Err(message)) => Err(SamplerError::Backend(message)),
        Err(_) => Err(SamplerError::Backend("the sampler's thread ended before it started".into())),
    }
}

fn run(
    frequency: i32,
    orders: &mpsc::Receiver<Order>,
    ready: &mpsc::SyncSender<Result<(), String>>,
    done: &mpsc::SyncSender<Result<Vec<Stack>, String>>,
) {
    let builder = ProfilerGuardBuilder::default().frequency(frequency);
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64", target_arch = "loongarch64"))]
    let builder = builder.blocklist(&BLOCKLIST);
    let guard = match builder.build() {
        Ok(guard) => guard,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    // A sender dropped without an order (the capture was dropped) is a discard.
    let wanted = matches!(orders.recv(), Ok(Order::Report));
    // The raw stacks are read while the timer runs, the names are looked up
    // after it stopped: the lookup is CPU the report must not count.
    let raw = if wanted { Some(guard.report().build_unresolved()) } else { None };
    drop(guard);
    let Some(raw) = raw else { return };
    let result = raw.map_err(|e| e.to_string()).map(|report| {
        report
            .data
            .into_iter()
            .map(|(frames, samples)| {
                let frames = Frames::from(frames);
                Stack {
                    thread: frames.thread_name.clone(),
                    frames: crate::native::without_the_samplers_frames(root_first(&frames)),
                    samples: u64::try_from(samples).unwrap_or(0),
                }
            })
            .collect()
    });
    let _ = done.send(result);
}

/// The function names of a stack, outermost first. `pprof` keeps the
/// innermost frame first, and inside one frame the innermost inlined
/// function first: only the last one, the function the code was compiled
/// into, is kept. `pprof` counts together every sample whose frames start at
/// the same functions, and keeps the address of the first of them: which
/// inlined function that address falls in says nothing of the others, and
/// naming it gave it the time of the whole function.
fn root_first(frames: &Frames) -> Vec<String> {
    frames.frames.iter().rev().filter_map(|frame| frame.last().map(pprof::Symbol::name)).collect()
}

impl Running for Sampler {
    fn finish(mut self: Box<Self>) -> Result<Vec<Stack>, SamplerError> {
        self.order.send(Order::Report).map_err(|_| SamplerError::Backend("the sampler's thread has ended".into()))?;
        let result = self.done.recv().map_err(|_| SamplerError::Backend("the sampler's thread has ended".into()))?;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        result.map_err(SamplerError::Backend)
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // Reached when the capture was dropped, not finished: stop the timer
        // and do not look anything up.
        let _ = self.order.send(Order::Discard);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::hint::black_box;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::native::start_native;
    use crate::test_lock::ONLY_ONE_CAPTURE_TEST_AT_A_TIME;

    /// A plain function with no span in it: only a sampler can see it.
    #[inline(never)]
    fn busy_loop_with_no_span(until: Instant) -> u64 {
        let mut acc = 0_u64;
        while Instant::now() < until {
            for i in 0..10_000_u64 {
                acc = black_box(acc.wrapping_add(i.wrapping_mul(2_654_435_761)));
            }
        }
        acc
    }

    #[test]
    fn a_function_with_no_span_is_sampled_and_a_second_capture_is_refused() {
        let _exclusive = ONLY_ONE_CAPTURE_TEST_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let capture = start_native(499).expect("the sampler starts");
        assert_eq!(start_native(99).unwrap_err(), SamplerError::Busy, "one capture at a time");
        assert!(crate::start().is_err(), "a span capture is refused while a native one runs");
        let worker = std::thread::Builder::new()
            .name("sampled-busy".into())
            .spawn(|| busy_loop_with_no_span(Instant::now() + Duration::from_millis(600)))
            .expect("the busy thread starts");
        black_box(worker.join().expect("the busy thread ends"));
        let (table, elapsed) = capture.stop().expect("the capture ends");
        assert!(elapsed >= Duration::from_millis(500));
        let text = crate::collapsed::render(&table);
        let line = text
            .lines()
            .find(|l| l.contains("busy_loop_with_no_span"))
            .unwrap_or_else(|| panic!("the busy function is in the profile:\n{text}"));
        assert!(line.starts_with("thread:sampled-busy;"), "rooted at its thread: {line}");
        assert!(
            !text.contains("libunwind") && !text.contains("trace_unsynchronized"),
            "the sampler's own frames:\n{text}"
        );
        // The slot is free again.
        start_native(99).expect("a new capture starts after the first").stop().expect("and ends");
    }

    /// The first sample of a function may fall in one inlined there: the name
    /// is the compiled function's, for every sample counted with it.
    #[test]
    fn an_inlined_function_does_not_take_the_time_of_the_one_that_holds_it() {
        let named = |name: &str| pprof::Symbol {
            name: Some(name.as_bytes().to_vec()),
            addr: None,
            lineno: None,
            filename: None,
        };
        let frames = Frames {
            frames: vec![vec![named("wrapping_mul"), named("busy_loop")], vec![], vec![named("main")]],
            thread_name: "t".into(),
            thread_id: 1,
            sample_timestamp: std::time::SystemTime::UNIX_EPOCH,
        };
        assert_eq!(root_first(&frames), ["main", "busy_loop"]);
    }

    #[test]
    fn a_dropped_capture_frees_the_slot_without_a_report() {
        let _exclusive = ONLY_ONE_CAPTURE_TEST_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(start_native(99).expect("the sampler starts"));
        start_native(99).expect("the slot is free").stop().expect("and the capture ends");
    }
}
