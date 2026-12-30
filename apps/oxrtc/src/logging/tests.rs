use std::sync::{Arc, Mutex};

use log::Log as _;
use oxrtc_logsink::line::{MAX_MESSAGE_BYTES, MAX_MODULE_BYTES, MAX_VALUE_BYTES};
use tracing_subscriber::fmt::MakeWriter;

use super::*;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Buffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buffer {
    type Writer = Buffer;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Buffer {
    fn lines(&self) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap().lines().map(str::to_owned).collect()
    }
}

/// Runs `f` under the real formatter and the filter of `levels`; returns the lines.
fn capture_with(levels: Levels, f: impl FnOnce()) -> Vec<String> {
    let buffer = Buffer::default();
    let format = tracing_subscriber::fmt::layer().event_format(ConsoleFormat::default()).with_writer(buffer.clone());
    let subscriber = tracing_subscriber::registry().with(ModuleFilter::new(levels)).with(format);
    tracing::subscriber::with_default(subscriber, f);
    buffer.lines()
}

fn section(level: &str, modules: &[(&str, &str)]) -> LogSection {
    LogSection {
        level: level.to_owned(),
        modules: modules.iter().map(|(m, l)| ((*m).to_owned(), (*l).to_owned())).collect(),
        ..LogSection::default()
    }
}

/// Runs `f` under the real formatter and filter at `level`; returns the lines.
fn capture(level: &str, f: impl FnOnce()) -> Vec<String> {
    capture_with(Levels::from_section(&section(level, &[])).0, f)
}

fn assert_shape(line: &str, word: &str, module: &str) {
    let mut parts = line.splitn(4, ' ');
    let time = parts.next().unwrap();
    assert_eq!(time.len(), 12, "{line}");
    assert!(time.chars().enumerate().all(|(i, c)| match i {
        2 | 5 => c == ':',
        8 => c == '.',
        _ => c.is_ascii_digit(),
    }));
    assert_eq!(parts.next(), Some(word), "{line}");
    assert_eq!(parts.next(), Some(format!("[{module}]").as_str()), "{line}");
}

#[test]
fn lines_have_go2rtc_shape() {
    let lines = capture("trace", || {
        tracing::info!(target: "oxrtc_api::routes", stream = "cam", sources = 2, "api: stream set");
        tracing::warn!(target: "oxrtc_core::slot", error = "a b", "source stopped, retrying");
        tracing::error!(target: "oxrtc", "bye");
        tracing::info!(target: "oxrtc::app", addr = "127.0.0.1:1", "rtsp: listen");
        tracing::debug!(target: "oxrtc_webrtc::server", "d");
        tracing::trace!(target: "elsewhere::x", empty = "", "t");
    });
    assert_eq!(lines.len(), 6, "{lines:?}");
    assert_shape(&lines[0], "INF", "api");
    assert!(lines[0].ends_with("[api] stream set stream=cam sources=2"), "{}", lines[0]);
    assert_shape(&lines[1], "WRN", "streams");
    assert!(lines[1].ends_with("source stopped, retrying error=\"a b\""), "{}", lines[1]);
    assert_shape(&lines[2], "ERR", "app");
    assert_shape(&lines[3], "INF", "rtsp");
    assert!(lines[3].ends_with("[rtsp] listen addr=127.0.0.1:1"), "{}", lines[3]);
    assert_shape(&lines[4], "DBG", "webrtc");
    assert_shape(&lines[5], "TRC", "elsewhere");
    assert!(lines[5].ends_with("t empty=\"\""));
}

#[test]
fn one_event_is_one_bounded_line() {
    let long = "x".repeat(10 * MAX_MESSAGE_BYTES);
    let lines = capture("info", || {
        tracing::info!(target: "oxrtc", "two\nlines\r\x1b[31m");
        tracing::info!(target: "oxrtc", value = %long, "{long}");
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].ends_with("two lines  [31m"), "{}", lines[0]);
    assert!(lines[1].len() < MAX_MESSAGE_BYTES + MAX_VALUE_BYTES + 64, "{}", lines[1].len());
    // A `log` target is free text: it cannot break the line either.
    let forged = line("00:00:00.000", Level::INFO, "evil\n00:00:00.000 ERR [api]", "m", &[]);
    assert!(!forged.contains('\n'), "{forged}");
    let long_target = "t".repeat(10 * MAX_MODULE_BYTES);
    assert!(line("00:00:00.000", Level::INFO, &long_target, "m", &[]).len() < MAX_MODULE_BYTES + 32);
}

#[test]
fn the_level_filters_and_noisy_crates_are_capped() {
    let lines = capture("warn", || {
        tracing::info!(target: "oxrtc", "hidden");
        tracing::warn!(target: "oxrtc", "shown");
    });
    assert_eq!(lines.len(), 1);
    let lines = capture("debug", || {
        tracing::debug!(target: "str0m::rtp", "flood");
        tracing::info!(target: "str0m::rtp", "kept");
        tracing::debug!(target: "oxrtc_ffmpeg", "kept");
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
}

#[test]
fn a_module_with_a_level_of_its_own_shows_it_and_no_other_module_does() {
    // go2rtc's `log.hls: debug` under `log.level: warn`: the HLS module's
    // debug lines, and only those, besides the warnings.
    let levels = Levels::from_section(&section("warn", &[("hls", "debug")])).0;
    let lines = capture_with(levels, || {
        tracing::debug!(target: "oxrtc_api::hls", "hls debug");
        tracing::debug!(target: "oxrtc_api::routes", "api debug");
        tracing::debug!(target: "oxrtc_rtsp_server", "rtsp debug");
        tracing::info!(target: "oxrtc_api::hls", "hls info");
        tracing::warn!(target: "oxrtc_api::routes", "api warning");
        tracing::trace!(target: "oxrtc_api::hls", "hls trace");
    });
    let shown: Vec<&str> = lines.iter().map(|l| l.splitn(4, ' ').nth(3).unwrap()).collect();
    assert_eq!(shown, ["hls debug", "hls info", "api warning"], "{lines:?}");
}

#[test]
fn a_module_can_be_quieter_than_the_server_and_a_noisy_dependency_stays_capped() {
    let levels = Levels::from_section(&section("debug", &[("api", "error"), ("webrtc", "trace")])).0;
    let lines = capture_with(levels, || {
        tracing::warn!(target: "oxrtc_api::routes", "api warning");
        tracing::error!(target: "oxrtc_api::routes", "api error");
        tracing::debug!(target: "hyper::proto", "hyper debug is a flood under api");
        tracing::trace!(target: "oxrtc_webrtc::server", "webrtc trace");
        tracing::trace!(target: "str0m::rtp", "str0m trace stays capped at info");
        tracing::info!(target: "str0m::rtp", "str0m info");
    });
    let shown: Vec<&str> = lines.iter().map(|l| l.splitn(4, ' ').nth(3).unwrap()).collect();
    assert_eq!(shown, ["api error", "webrtc trace", "str0m info"], "{lines:?}");
}

#[test]
fn a_log_record_is_filtered_by_its_own_target_and_module() {
    let record = |target: &'static str, level| {
        Bridge.log(&log::Record::builder().args(format_args!("{target}")).level(level).target(target).build());
    };
    let levels = Levels::from_section(&section("info", &[("rtsp", "trace")])).0;
    let lines = capture_with(levels, || {
        record("retina::client", log::Level::Trace);
        record("elsewhere", log::Level::Trace);
        record("elsewhere", log::Level::Info);
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_shape(&lines[0], "TRC", "rtsp");
    assert_shape(&lines[1], "INF", "elsewhere");
}

#[test]
fn retina_warnings_are_demoted_to_debug() {
    assert_eq!(bridged_level("retina", log::Level::Warn), log::Level::Debug);
    assert_eq!(bridged_level("retina::client", log::Level::Warn), log::Level::Debug);
    assert_eq!(bridged_level("retina", log::Level::Error), log::Level::Error);
    assert_eq!(bridged_level("retinal", log::Level::Warn), log::Level::Warn);
    assert_eq!(bridged_level("other", log::Level::Warn), log::Level::Warn);
    let record = |target: &'static str, level| {
        Bridge.log(&log::Record::builder().args(format_args!("late packet")).level(level).target(target).build());
    };
    let at_info = capture("info", || {
        record("retina::client", log::Level::Warn);
        record("other", log::Level::Warn);
    });
    assert_eq!(at_info.len(), 1, "{at_info:?}");
    assert_shape(&at_info[0], "WRN", "other");
    let at_debug = capture("debug", || record("retina::client", log::Level::Warn));
    assert_eq!(at_debug.len(), 1, "{at_debug:?}");
    assert_shape(&at_debug[0], "DBG", "rtsp");
    assert!(at_debug[0].ends_with("late packet"), "{}", at_debug[0]);
}

#[test]
fn the_levels_change_while_the_subscriber_runs() {
    // The reload handle `LogHandle::apply` holds, over the same layer: what
    // is swapped is seen by the next event, with no restart.
    let buffer = Buffer::default();
    let (filter, handle) = reload::Layer::new(ModuleFilter::new(Levels::default()));
    let format = tracing_subscriber::fmt::layer().event_format(ConsoleFormat::default()).with_writer(buffer.clone());
    let subscriber = tracing_subscriber::registry().with(filter).with(format);
    tracing::subscriber::with_default(subscriber, || {
        tracing::trace!(target: "oxrtc_rtsp_server", "before");
        handle.reload(ModuleFilter::new(Levels::from_section(&section("info", &[("rtsp", "trace")])).0)).unwrap();
        tracing::trace!(target: "oxrtc_rtsp_server", "after");
        tracing::trace!(target: "oxrtc_api::routes", "another module");
        handle.reload(ModuleFilter::new(Levels::default())).unwrap();
        tracing::trace!(target: "oxrtc_rtsp_server", "back");
    });
    let lines = buffer.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].ends_with("[rtsp] after"), "{}", lines[0]);
}

#[test]
fn levels() {
    assert_eq!(filter::parse_level("INFO"), Some(LevelFilter::INFO));
    assert_eq!(filter::parse_level("trace"), Some(LevelFilter::TRACE));
    assert_eq!(filter::parse_level("disabled"), Some(LevelFilter::OFF));
    assert_eq!(filter::parse_level("loud"), None);
    assert_eq!(log_max(LevelFilter::OFF), log::LevelFilter::Off);
    assert_eq!(log_max(LevelFilter::DEBUG), log::LevelFilter::Debug);
}

#[test]
fn what_is_wrong_with_the_section_is_said_and_the_rest_applies() {
    let (levels, said) =
        Levels::from_section(&section("loud", &[("apii", "trace"), ("api", "louder"), ("hls", "debug")]));
    assert_eq!(levels.of("api"), LevelFilter::INFO, "an unknown level falls back to the server's");
    assert_eq!(levels.of("hls"), LevelFilter::DEBUG);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[0].contains("log.level") && said[0].contains("using info"), "{}", said[0]);
    // In the order of the file's keys (sorted): `api` before `apii`.
    assert!(said[1].contains("log.api \"louder\"") && said[1].contains("log.level applies"), "{}", said[1]);
    assert!(said[2].starts_with("log.apii is not a module: api, app, "), "{}", said[2]);
    assert_eq!(levels.most_verbose(), LevelFilter::DEBUG);
}

/// The real stack (`build`, what `init` installs) with a profiler span read
/// through it: a capture sees the span, the console and the log ring never
/// do, and with no capture the span is not even created (D152).
#[test]
fn the_profiler_reads_its_spans_through_the_real_stack_and_nothing_else_does() {
    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Vec<u8>>>);
    impl oxrtc_logsink::sink::Sink for Memory {
        fn write_line(&mut self, line: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().extend_from_slice(line);
            Ok(())
        }
    }
    let out = Memory::default();
    let sink = out.clone();
    let standard = move || Ok(Box::new(sink.clone()) as Box<dyn oxrtc_logsink::sink::Sink>);
    let (subscriber, handle) = build(Box::new(standard), Terminal::default()).unwrap();
    let work = || {
        let span = oxrtc_core::prof_span!("stack_test_span");
        tracing::info!(target: "oxrtc_api::routes", "api: inside the span");
        drop(span);
    };
    tracing::subscriber::with_default(subscriber, || {
        // No capture: nothing is recorded, the event is logged as ever.
        work();
        let guard = oxrtc_diag::start().expect("no other capture runs in this binary's tests at once");
        work();
        let (table, _) = guard.stop();
        let names: Vec<String> = table.rows().iter().map(|r| r.path.join(";")).collect();
        assert_eq!(names, ["stack_test_span"], "one span, from the capture only");
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    let console = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
    assert_eq!(console.matches("inside the span").count(), 2, "{console}");
    assert!(!console.contains("stack_test_span"), "the console never reads a profiler span: {console}");
    assert!(!handle.memory().text().contains("stack_test_span"));
}
