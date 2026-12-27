//! `-d` / `--daemon`: run in the background, as go2rtc does by starting itself
//! again and exiting, and as go2rtc does not: a marker in the child's
//! environment says it is the child, so that a parent that is not process 1
//! (a user session's manager, a container's init) never starts it again in a
//! loop. On Windows the child is started detached from the console and in a
//! process group of its own (go2rtc refuses there, D112).

use std::process::{Command, Stdio};

/// What `-d` made of this process.
#[derive(Debug, PartialEq, Eq)]
pub enum Daemon {
    /// This process is the one that runs.
    Here,
    /// Another one runs, with this process id; this one exits.
    Started(u32),
    /// Not on this system.
    Unsupported,
    /// The new process could not be started.
    Failed(String),
}

/// The variable that tells the child it is one.
pub const CHILD_MARKER: &str = "OXRTC_DAEMON_CHILD";

/// What is printed on a system with no background mode.
pub const UNSUPPORTED: &str = "Daemon mode is not supported on this system";

/// Windows' `CREATE_NEW_PROCESS_GROUP`: a Ctrl+C or Ctrl+Break of the
/// console the parent ran in is not sent to the child.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Windows' `DETACHED_PROCESS`: the child has no console, so closing the
/// parent's window does not end it.
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// Whether this process is the background run already (the one a `-d` started,
/// or an orphan of init), which has nothing left to detach.
pub fn is_daemon() -> bool {
    std::env::var_os(CHILD_MARKER).is_some() || parent_is_init()
}

/// Moves the run to the background: starts this program again with `args`,
/// its standard streams closed, in its own process group (detached from the
/// console on Windows).
pub fn detach(args: &[String]) -> Daemon {
    if is_daemon() {
        return Daemon::Here;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return Daemon::Failed(error.to_string()),
    };
    let mut command = Command::new(exe);
    command.args(args).env(CHILD_MARKER, "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if !apart(&mut command) {
        return Daemon::Unsupported;
    }
    match command.spawn() {
        Ok(child) => Daemon::Started(child.id()),
        Err(error) => Daemon::Failed(error.to_string()),
    }
}

/// Whether the parent is process 1: a container's init, or what adopts the
/// orphan of a daemon, which then is the daemon already.
#[cfg(unix)]
fn parent_is_init() -> bool {
    std::os::unix::process::parent_id() == 1
}

#[cfg(not(unix))]
fn parent_is_init() -> bool {
    false
}

/// Puts the child in a process group of its own; `false` on a system with
/// no such thing.
#[cfg(unix)]
fn apart(command: &mut Command) -> bool {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    true
}

#[cfg(windows)]
fn apart(command: &mut Command) -> bool {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    true
}

#[cfg(not(any(unix, windows)))]
fn apart(_command: &mut Command) -> bool {
    false
}
