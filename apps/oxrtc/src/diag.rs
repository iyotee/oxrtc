//! The profiler's wiring (F21D2, D152): what the binary tells the API about
//! its own process (resident memory, threads: the library has no operating
//! system call of its own), the listener of `profiling.listen` and the state
//! that serves `/debug/pprof`.

use std::net::SocketAddr;
use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_api::{ApiState, ProcessProbe, ThreadRow};
use oxrtc_core::CancellationToken;
use tokio::net::TcpListener;
use tokio_util::task::TaskTracker;

use crate::app::StartError;
use crate::listen;

/// This process, as the heap profile and `threadcreate` read it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Process;

impl ProcessProbe for Process {
    fn resident_bytes(&self) -> Option<u64> {
        resident()
    }

    fn threads(&self) -> Option<Vec<(String, u64)>> {
        threads()
    }

    fn thread_table(&self) -> Option<Vec<ThreadRow>> {
        thread_table()
    }
}

#[cfg(target_os = "linux")]
fn resident() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib = status.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    kib.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|kib| kib.saturating_mul(1024))
}

#[cfg(not(target_os = "linux"))]
fn resident() -> Option<u64> {
    let pid = sysinfo::get_current_pid().ok()?;
    let mut system = sysinfo::System::new();
    system.refresh_process(pid);
    system.process(pid).map(sysinfo::Process::memory)
}

/// Linux names every thread (`/proc/self/task/<tid>/comm`); no other system
/// of the three lists them without an operating system call of its own.
#[cfg(target_os = "linux")]
fn threads() -> Option<Vec<(String, u64)>> {
    let mut by_name = std::collections::BTreeMap::<String, u64>::new();
    for task in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        let name = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default();
        *by_name.entry(name.trim().to_owned()).or_default() += 1;
    }
    Some(by_name.into_iter().collect())
}

#[cfg(not(target_os = "linux"))]
fn threads() -> Option<Vec<(String, u64)>> {
    None
}

/// Most threads read for the table: a runaway count is not worth the walk.
#[cfg(target_os = "linux")]
const MAX_THREAD_ROWS: usize = 4096;

/// One row per thread: its id, its name and the CPU time it has used
/// (`utime` and `stime` of `/proc/self/task/<tid>/stat`, in clock ticks of
/// 1/100 s: the kernel's `USER_HZ` on every Linux port this builds for).
#[cfg(target_os = "linux")]
fn thread_table() -> Option<Vec<ThreadRow>> {
    let mut rows = Vec::new();
    for task in std::fs::read_dir("/proc/self/task").ok()?.flatten().take(MAX_THREAD_ROWS) {
        let id = task.file_name().to_string_lossy().parse::<u64>().ok()?;
        let name = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default().trim().to_owned();
        let cpu_seconds = std::fs::read_to_string(task.path().join("stat")).ok().as_deref().and_then(cpu_of_stat);
        rows.push(ThreadRow { id, name, cpu_seconds });
    }
    rows.sort_by_key(|row| row.id);
    Some(rows)
}

/// Seconds of CPU a `stat` line says: fields 14 and 15, counted after the
/// parenthesised name (which may hold spaces and parentheses itself).
#[cfg(any(target_os = "linux", test))]
fn cpu_of_stat(stat: &str) -> Option<f64> {
    let after = stat.get(stat.rfind(')')? + 1..)?;
    let mut fields = after.split_whitespace();
    // The state is field 3: utime and stime are 11 and 12 fields further.
    let utime: u64 = fields.by_ref().nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some((utime + stime) as f64 / 100.0)
}

#[cfg(not(target_os = "linux"))]
fn thread_table() -> Option<Vec<ThreadRow>> {
    None
}

/// Binds `profiling.listen` when the section is on and has an address of its
/// own; `None` otherwise (the routes are then on the API's listener).
pub(crate) async fn bind(config: &Config) -> Result<Option<(TcpListener, SocketAddr)>, StartError> {
    let section = &config.profiling;
    if !section.enabled || section.listen.is_empty() {
        return Ok(None);
    }
    let addr = listen::parse("profiling.listen", &section.listen).map_err(StartError::Config)?;
    let listener =
        TcpListener::bind(addr).await.map_err(|source| StartError::Bind { what: "profiling.listen", addr, source })?;
    let bound = listener.local_addr().unwrap_or(addr);
    Ok(Some((listener, bound)))
}

/// `api` with the profiler's routes when `profiling.enabled`; `cancel` ends a
/// capture that is running when the server stops.
pub(crate) fn apply(config: &Config, api: ApiState, cancel: &CancellationToken) -> Result<ApiState, StartError> {
    let section = &config.profiling;
    let Some(auth) = section.auth().map_err(|e| StartError::Config(e.to_string()))? else { return Ok(api) };
    if auth == oxrtc_api::Auth::Unauthenticated {
        // An open profiler is an explicit opt-in, and a logged one (D7).
        tracing::warn!(
            "profiling: no credentials (profiling.allow_unauthenticated: true): anyone who reaches it can profile"
        );
    }
    let dedicated = !section.listen.is_empty();
    let api = api.with_profiling(auth, section.max_seconds, dedicated, Some(Arc::new(Process)), cancel.child_token());
    if section.sampler != oxrtc_api::config::SamplerKind::Native {
        return Ok(api);
    }
    let hz = u32::try_from(section.hz).unwrap_or(oxrtc_diag::DEFAULT_HZ);
    tracing::info!(hz, "profiling: the native CPU sampler answers /debug/pprof/profile");
    Ok(api.with_native_sampler(hz))
}

/// Serves the profiler's routes on their own listener.
pub(crate) fn serve(listener: TcpListener, api: &ApiState, cancel: CancellationToken, tasks: &TaskTracker) {
    let router = oxrtc_api::profiler_router(api.clone());
    tasks.spawn(async move {
        let limits = oxrtc_api::ServeLimits::default();
        if let Err(error) = oxrtc_api::serve_with_limits(listener, router, cancel, limits).await {
            tracing::error!("profiling: server stopped: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_time_of_a_thread_is_read_past_a_name_with_parentheses() {
        // utime 250 and stime 50 ticks: 3 s, whatever the name holds.
        let stat =
            "4242 (tokio (rt) worker) S 1 4242 4242 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 8 0 100 1000 100 1844";
        assert_eq!(cpu_of_stat(stat), Some(3.0));
        assert_eq!(cpu_of_stat("garbage"), None);
        assert_eq!(cpu_of_stat("1 (x) S 1"), None);
    }

    #[test]
    fn this_process_tells_its_resident_memory_and_on_linux_its_threads() {
        let resident = Process.resident_bytes().expect("every supported system tells it");
        assert!(resident > 1 << 20, "{resident} bytes resident");
        let threads = Process.threads();
        assert_eq!(threads.is_some(), cfg!(target_os = "linux"), "only Linux names its threads");
        if let Some(threads) = threads {
            assert!(threads.iter().map(|(_, n)| n).sum::<u64>() >= 1, "{threads:?}");
        }
    }
}
