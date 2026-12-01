//! `-d` / `--daemon`: run in the background, as go2rtc does by starting itself
//! again and exiting, and as go2rtc does not: a marker in the child's
//! environment says it is the child, so that a parent that is not process 1
//! (a user session's manager, a container's init) never starts it again in a
//! loop.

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

/// go2rtc's line on Windows.
pub const UNSUPPORTED: &str = "Daemon mode is not supported on Windows";

/// Moves the run to the background: starts this program again with `args`,
/// its standard streams closed, in its own process group.
#[cfg(unix)]
pub fn detach(args: &[String]) -> Daemon {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    if std::env::var_os(CHILD_MARKER).is_some() || std::os::unix::process::parent_id() == 1 {
        return Daemon::Here;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return Daemon::Failed(error.to_string()),
    };
    match Command::new(exe)
        .args(args)
        .env(CHILD_MARKER, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    {
        Ok(child) => Daemon::Started(child.id()),
        Err(error) => Daemon::Failed(error.to_string()),
    }
}

/// There is no background mode on Windows: go2rtc says so and stops.
#[cfg(not(unix))]
pub fn detach(_args: &[String]) -> Daemon {
    Daemon::Unsupported
}
