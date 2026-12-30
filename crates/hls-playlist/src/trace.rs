//! A recorded trace of a live playlist (`bench/hls_src/record_traces.py`):
//! every distinct playlist a client polling an origin saw, in order, each
//! headed by `#@t=<ms>` (`#@delta t=<ms>` for the same poll asked for a delta
//! update), and `#@restart` where the origin was restarted.

/// One playlist of a trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// When it was read, in milliseconds from the start.
    pub at_ms: u64,
    /// It is the delta update of the same poll as the one before.
    pub delta: bool,
    /// The origin was restarted before it.
    pub after_restart: bool,
    /// The playlist.
    pub text: String,
}

/// The playlists of a trace.
pub fn read(trace: &str) -> Vec<Snapshot> {
    let mut snapshots: Vec<Snapshot> = Vec::new();
    let mut restart = false;
    for line in trace.lines() {
        let header = line
            .strip_prefix("#@delta t=")
            .map(|t| (true, t))
            .or_else(|| line.strip_prefix("#@t=").map(|t| (false, t)));
        if line == "#@restart" {
            restart = true;
        } else if let Some((delta, at)) = header {
            snapshots.push(Snapshot {
                at_ms: at.trim().parse().unwrap_or(0),
                delta,
                after_restart: std::mem::take(&mut restart),
                text: String::new(),
            });
        } else if let Some(last) = snapshots.last_mut() {
            last.text.push_str(line);
            last.text.push('\n');
        }
    }
    snapshots
}
