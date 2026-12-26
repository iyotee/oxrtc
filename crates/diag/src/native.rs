//! The native CPU sampler, seen from the rest of oxrtc (F21D3).
//!
//! A sampling profiler reads every thread's stack at a fixed rate, so code
//! with no [`oxrtc_core::prof_span!`] shows up too: that is what the span
//! profiler cannot do, and why `profiling.sampler: native` exists. Reading
//! another thread's stack takes a signal handler (or a suspended thread),
//! which is `unsafe`, which this workspace forbids: the one backend is the
//! `pprof` crate (Linux and macOS, behind the `sampler` feature), and
//! nothing outside this module and `native_backend.rs` knows it. Windows
//! has no safe sampler; `docs/PROFILING.md` gives ETW for it.
//!
//! What the backend returns is a list of [`Stack`]s (a thread, the function
//! names root first, a sample count); [`table_from_stacks`] folds them into
//! the same [`SpanTable`] the span profiler fills, so `pprof::encode`,
//! `collapsed::render` and `top::render` serve both with no second path.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::capture::{Busy, Slot};
use crate::table::SpanTable;

/// The sampling rate when `profiling.hz` is not set.
pub const DEFAULT_HZ: u32 = 99;
/// The highest rate `profiling.hz` accepts.
pub const MAX_HZ: u32 = 1000;
/// Distinct paths one native table keeps (the span table keeps 4,096): a
/// stack puts one path per frame depth, so a capture of a few hundred
/// distinct stacks already needs several thousand.
pub const NATIVE_MAX_PATHS: usize = 16_384;
/// Frames kept of one stack, counted from the root.
pub const MAX_STACK_FRAMES: usize = 128;
/// Bytes kept of one function name.
pub const MAX_SYMBOL_BYTES: usize = 200;
/// Distinct function names leaked for the process's lifetime (a table path
/// is a chain of `&'static str`, see `intern.rs`): at most
/// `MAX_SYMBOLS * MAX_SYMBOL_BYTES`, about 6 MiB, whatever the binary holds.
pub const MAX_SYMBOLS: usize = 32_768;
/// The name a function past [`MAX_SYMBOLS`] is counted under.
pub const OTHER_SYMBOL: &str = "<other symbols>";
/// The frame that stands for the callers a stack deeper than
/// [`MAX_STACK_FRAMES`] lost.
pub const TRUNCATED: &str = "<truncated callers>";

/// Why a native capture did not start or did not finish.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SamplerError {
    /// This build or this system cannot sample: the plain message says why
    /// and what to do.
    #[error("{0}")]
    Unavailable(&'static str),
    /// Another capture holds the one slot.
    #[error("a capture is already running")]
    Busy,
    /// `hz` outside 1 to [`MAX_HZ`].
    #[error("the sampling rate must be between 1 and {MAX_HZ} Hz")]
    Rate,
    /// The backend failed to start or to report.
    #[error("the native sampler failed: {0}")]
    Backend(String),
}

impl From<Busy> for SamplerError {
    fn from(_: Busy) -> Self {
        Self::Busy
    }
}

/// One sampled call stack and how many samples had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    /// The thread's name (empty when it has none).
    pub thread: String,
    /// The functions, outermost (the thread's entry point) first.
    pub frames: Vec<String>,
    /// How many samples had exactly this stack.
    pub samples: u64,
}

/// What a backend does for one capture: stops sampling and gives the stacks.
pub(crate) trait Running: Send {
    fn finish(self: Box<Self>) -> Result<Vec<Stack>, SamplerError>;
}

/// A function name that belongs to the sampler itself: the frames of the
/// signal handler's own unwinder sit at the leaf of every sampled stack
/// (`backtrace::backtrace::libunwind::trace`, `backtrace::backtrace::
/// trace_unsynchronized`, `<pprof::backtrace::...::Trace>::trace`), and no
/// code of oxrtc's is above them. Dropped from the leaf side only, so a real
/// function of the program that happens to be named alike stays.
#[cfg(any(all(unix, feature = "sampler"), test))]
fn is_the_samplers_own_frame(name: &str) -> bool {
    name.starts_with("backtrace::")
        || name.contains("pprof::backtrace")
        || name.contains("pprof::profiler")
        || name.contains("perf_signal_handler")
}

/// `frames` outermost first, without the sampler's own frames at the leaf
/// end (the last elements).
#[cfg(any(all(unix, feature = "sampler"), test))]
pub(crate) fn without_the_samplers_frames(mut frames: Vec<String>) -> Vec<String> {
    while frames.last().is_some_and(|name| is_the_samplers_own_frame(name)) {
        frames.pop();
    }
    frames
}

/// Why this build cannot sample, or `None` when it can.
pub fn unavailable_reason() -> Option<&'static str> {
    if cfg!(not(unix)) {
        Some(
            "the native sampler does not exist on Windows (a sampling profiler needs signals or thread suspension, \
             which is unsafe code): use profiling.sampler: spans, or ETW as docs/PROFILING.md describes",
        )
    } else if cfg!(not(any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "loongarch64"
    ))) {
        // `pprof` can keep its signal handler out of libc, libgcc, pthread
        // and the vdso (the frames that can deadlock it) only on these.
        Some(
            "the native sampler needs x86_64, aarch64, riscv64 or loongarch64: on this CPU its signal handler \
             could not be kept out of the C library's frames, which can deadlock the process; use profiling.sampler: spans",
        )
    } else if cfg!(not(feature = "sampler")) {
        Some(
            "this build has no native sampler: build with --features profiling-sampler, or use profiling.sampler: spans",
        )
    } else {
        None
    }
}

/// Whether `profiling.sampler: native` can run in this build.
pub fn native_available() -> bool {
    unavailable_reason().is_none()
}

/// A native capture in progress: [`NativeCapture::stop`] ends it.
pub struct NativeCapture {
    started: Instant,
    hz: u32,
    running: Box<dyn Running>,
    _slot: Slot,
}

impl std::fmt::Debug for NativeCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeCapture").field("hz", &self.hz).finish_non_exhaustive()
    }
}

/// Starts a native capture at `hz`. It takes the same one slot as
/// [`crate::start`]: a span capture and a native one never run together.
pub fn start_native(hz: u32) -> Result<NativeCapture, SamplerError> {
    if !(1..=MAX_HZ).contains(&hz) {
        return Err(SamplerError::Rate);
    }
    if let Some(reason) = unavailable_reason() {
        return Err(SamplerError::Unavailable(reason));
    }
    let slot = Slot::take()?;
    let running = backend_start(hz)?;
    Ok(NativeCapture { started: Instant::now(), hz, running, _slot: slot })
}

#[cfg(all(unix, feature = "sampler"))]
fn backend_start(hz: u32) -> Result<Box<dyn Running>, SamplerError> {
    crate::native_backend::start(hz)
}

#[cfg(not(all(unix, feature = "sampler")))]
fn backend_start(_hz: u32) -> Result<Box<dyn Running>, SamplerError> {
    Err(SamplerError::Unavailable("no native sampler in this build"))
}

impl NativeCapture {
    /// Stops sampling and folds the stacks into a table. Blocking: the names
    /// of the functions are looked up here, which takes a moment on a large
    /// binary (call it from a blocking thread, not a runtime worker).
    pub fn stop(self) -> Result<(SpanTable, Duration), SamplerError> {
        let elapsed = self.started.elapsed();
        let hz = self.hz;
        let stacks = self.running.finish()?;
        Ok((table_from_stacks(&stacks, hz), elapsed))
    }
}

/// Folds sampled stacks into a table: the thread's name is the root, each
/// sample is worth one period (`1 / hz` second) of busy time.
pub fn table_from_stacks(stacks: &[Stack], hz: u32) -> SpanTable {
    let period = 1_000_000_000_u64 / u64::from(hz.clamp(1, MAX_HZ));
    let mut table = SpanTable::with_limit(NATIVE_MAX_PATHS);
    for stack in stacks {
        let mut path: Vec<&'static str> = Vec::with_capacity(stack.frames.len().min(MAX_STACK_FRAMES) + 2);
        path.push(symbol(&thread_label(&stack.thread)));
        // A stack deeper than the limit loses its ROOT end, never its leaf: the
        // leaf is the function that was running, and cutting it would put its
        // time on its caller. The cut is marked.
        let cut = stack.frames.len().saturating_sub(MAX_STACK_FRAMES);
        if cut > 0 {
            path.push(TRUNCATED);
        }
        path.extend(stack.frames.iter().skip(cut).map(|name| symbol(name)));
        table.record_stack(&path, stack.samples.saturating_mul(period), stack.samples);
    }
    table
}

fn thread_label(name: &str) -> String {
    if name.is_empty() { "thread:unnamed".to_owned() } else { format!("thread:{name}") }
}

/// The name as the table keeps it: no byte that would break a collapsed
/// stack (`;`, a space, a control character), cut at [`MAX_SYMBOL_BYTES`],
/// without the `::h<16 hex digits>` hash Rust appends to a symbol.
fn clean(name: &str) -> String {
    let name = strip_hash(name);
    let mut out = String::with_capacity(name.len().min(MAX_SYMBOL_BYTES));
    for c in name.chars() {
        if out.len() + c.len_utf8() > MAX_SYMBOL_BYTES {
            break;
        }
        out.push(if c == ';' || c == ' ' || c.is_control() { '_' } else { c });
    }
    out
}

fn strip_hash(name: &str) -> &str {
    match name.rfind("::h") {
        Some(at) => {
            let hash = name.get(at + 3..).unwrap_or_default();
            if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                name.get(..at).unwrap_or(name)
            } else {
                name
            }
        }
        None => name,
    }
}

/// The leaked, shared copy of `name`; [`OTHER_SYMBOL`] once the set is full.
fn symbol(name: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let cleaned = clean(name);
    let mut names = NAMES.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = names.get(&cleaned) {
        return found;
    }
    if names.len() >= MAX_SYMBOLS {
        return OTHER_SYMBOL;
    }
    let leaked: &'static str = Box::leak(cleaned.clone().into_boxed_str());
    names.insert(cleaned, leaked);
    leaked
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn stack(thread: &str, frames: &[&str], samples: u64) -> Stack {
        Stack { thread: thread.into(), frames: frames.iter().map(|f| (*f).to_owned()).collect(), samples }
    }

    #[test]
    fn samples_become_busy_time_at_the_period_of_the_rate() {
        let table = table_from_stacks(&[stack("w", &["main", "busy_loop"], 10)], 100);
        let rows = table.rows();
        let leaf = rows.iter().find(|r| r.path.last() == Some(&"busy_loop")).expect("the leaf is a row");
        assert_eq!((leaf.self_nanos, leaf.count), (100_000_000, 10), "10 samples at 100 Hz are 100 ms");
        assert_eq!(leaf.path.first(), Some(&"thread:w"));
    }

    #[test]
    fn two_stacks_sharing_a_prefix_share_its_rows() {
        let table = table_from_stacks(
            &[stack("w", &["main", "a"], 1), stack("w", &["main", "b"], 3), stack("", &["x"], 1)],
            100,
        );
        let rows = table.rows();
        let main = rows.iter().find(|r| r.path == ["thread:w", "main"]).expect("shared prefix");
        assert_eq!((main.total_nanos, main.self_nanos), (40_000_000, 0));
        assert!(rows.iter().any(|r| r.path == ["thread:unnamed", "x"]), "a thread with no name is named");
    }

    #[test]
    fn names_are_made_safe_for_the_collapsed_format_and_lose_their_hash() {
        assert_eq!(clean("<T as core::fmt::Debug>::fmt::h0123456789abcdef"), "<T_as_core::fmt::Debug>::fmt");
        assert_eq!(clean("a::hello"), "a::hello", "only a 16-digit hash goes");
        assert_eq!(clean(&"é".repeat(300)).len(), MAX_SYMBOL_BYTES);
        assert_eq!(clean("x;y\n"), "x_y_");
    }

    #[test]
    fn the_samplers_own_frames_are_dropped_from_the_leaf_end_only() {
        let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let sampled = names(&[
            "main",
            "busy_loop",
            "<pprof::backtrace::backtrace_rs::Trace as pprof::backtrace::Trace>::trace",
            "backtrace::backtrace::trace_unsynchronized",
            "backtrace::backtrace::libunwind::trace",
        ]);
        assert_eq!(without_the_samplers_frames(sampled), names(&["main", "busy_loop"]));
        // The program's own encoder, sampled at the leaf, is not the sampler's frame.
        let own = names(&["main", "oxrtc_diag::pprof::encode"]);
        assert_eq!(without_the_samplers_frames(own.clone()), own);
        assert!(without_the_samplers_frames(Vec::new()).is_empty());
    }

    #[test]
    fn a_symbol_is_leaked_once() {
        let a = symbol("native_test_symbol_once");
        let b = symbol("native_test_symbol_once");
        assert!(std::ptr::eq(a, b));
    }

    #[test]
    fn a_depth_past_the_limit_loses_its_callers_and_keeps_the_running_function() {
        let frames: Vec<String> = (0..MAX_STACK_FRAMES + 40).map(|i| format!("f{i}")).collect();
        let leaf = format!("f{}", MAX_STACK_FRAMES + 39);
        let table = table_from_stacks(&[Stack { thread: "t".into(), frames, samples: 1 }], 99);
        assert_eq!(table.len(), MAX_STACK_FRAMES + 2, "the thread, the cut marker and 128 frames");
        let rows = table.rows();
        let busy = rows.iter().find(|r| r.self_nanos > 0).expect("one row holds the sample");
        assert_eq!(busy.path.last().copied(), Some(leaf.as_str()), "the time is the running function's");
        assert_eq!(busy.path.get(1).copied(), Some(TRUNCATED));
    }

    #[test]
    fn the_rate_is_bounded_and_an_unbuilt_sampler_says_why() {
        assert_eq!(start_native(0).unwrap_err(), SamplerError::Rate);
        assert_eq!(start_native(MAX_HZ + 1).unwrap_err(), SamplerError::Rate);
        if !native_available() {
            let message = start_native(99).unwrap_err().to_string();
            assert!(message.contains("profiling.sampler: spans"), "the message names the way out: {message}");
        }
    }
}
