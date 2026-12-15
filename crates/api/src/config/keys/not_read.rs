//! go2rtc's keys that oxrtc does not serve, with the hint a user is given
//! (F22KY1): data, so that the page's "Not read" table, the JSON Schema
//! (`deprecated: true`, so a go2rtc file never lights up red for a key go2rtc
//! itself accepts) and the warning all say the same thing.

/// Where a not-read key lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotReadScope {
    /// A whole top-level section (`rtmp:`).
    Section,
    /// One key of a section (`api.static_dir`).
    Key,
}

/// One go2rtc key oxrtc does not serve.
#[derive(Clone, Copy, Debug)]
pub struct NotRead {
    /// The path: `rtmp`, `api.static_dir`.
    pub path: &'static str,
    /// Whether the path is a section or a key of one.
    pub scope: NotReadScope,
    /// What to do instead (never says "unknown").
    pub hint: &'static str,
}

const fn key(path: &'static str, hint: &'static str) -> NotRead {
    NotRead { path, scope: NotReadScope::Key, hint }
}

const fn section(path: &'static str, hint: &'static str) -> NotRead {
    NotRead { path, scope: NotReadScope::Section, hint }
}

const NO_PROGRAM: &str =
    "no source runs a program: exec:, echo: and expr: sources are refused (CLAUDE.md forbids a shell)";
const ROADMAP: &str = "not served yet: docs/PARITY.md names the milestone";

/// The rows, in go2rtc's order of sections. (`xiaomi:` and the other vendor
/// sections are accepted silently, `VENDOR_SECTIONS`: they are not here.)
pub const NOT_READ: &[NotRead] = &[
    key("api.static_dir", "the web interface is served from the binary; a directory of files is never read"),
    key(
        "api.allow_paths",
        "use the api.allow_* switches: each route that changes the server is off until the file allows it",
    ),
    key("rtsp.default_query", "a reader with no query gets every track; give the query in the URL (?video&audio)"),
    key("rtsp.pkt_size", "RTP payloads are sized for a 1500-byte link with room for a tunnel"),
    key("webrtc.filters", "the candidates' addresses are webrtc.listen's and webrtc.candidates"),
    key("app.modules", "no module can run a program"),
    section("echo", NO_PROGRAM),
    section("exec", NO_PROGRAM),
    section("expr", NO_PROGRAM),
    section("homekit", ROADMAP),
    section("ngrok", ROADMAP),
    section("pinggy", ROADMAP),
    section("preload", "a preload is asked with PUT /api/preload"),
    section("rtmp", ROADMAP),
    section("srtp", ROADMAP),
    section("webtorrent", ROADMAP),
    section("wyoming", ROADMAP),
];
