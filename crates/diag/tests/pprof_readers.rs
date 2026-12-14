//! The encoder's output read by the tools people actually use: `go tool
//! pprof` and an independent protobuf decoder. Both tests are `#[ignore]`d:
//! not every build machine has Go and Python with `protobuf` (the container
//! jobs have neither), and a test that passes without running is what the
//! repository's skip rule forbids. The Linux job of the CI runs them with
//! `-- --ignored` and `OXRTC_REQUIRE_PPROF_TOOLS=1`, which turns a missing
//! tool into a failure; by hand, `cargo test -p oxrtc-diag --test
//! pprof_readers -- --ignored`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;

use oxrtc_diag::SpanTable;

fn sample_table() -> SpanTable {
    let mut table = SpanTable::default();
    table.record(&["hub_publish"], 100_000_000);
    table.record(&["hub_publish", "hub_fan_out"], 60_000_000);
    table.record(&["hub_publish", "hub_fan_out"], 30_000_000);
    table.record(&["hub_publish", "queue_push"], 10_000_000);
    table.record(&["api_request"], 7_000_000);
    table
}

fn write_profile() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profile.pb");
    std::fs::write(&path, oxrtc_diag::pprof::encode(&sample_table(), 1_700_000_000_000_000_000, 30_000_000_000))
        .unwrap();
    (dir, path)
}

fn tool_or_stop(output: std::io::Result<std::process::Output>, tool: &str) -> Option<std::process::Output> {
    match output {
        Ok(output) => Some(output),
        Err(error) => {
            assert!(
                std::env::var_os("OXRTC_REQUIRE_PPROF_TOOLS").is_none(),
                "{tool} is required and is not runnable: {error}"
            );
            eprintln!("not run: {tool} is not runnable here ({error})");
            None
        }
    }
}

#[test]
#[ignore = "needs `go`: run by the Linux job of the CI and by hand, see the module documentation"]
fn go_tool_pprof_reads_the_profile() {
    let (_dir, path) = write_profile();
    let top = Command::new("go").args(["tool", "pprof", "-top", "-nodecount=20"]).arg(&path).output();
    let Some(top) = tool_or_stop(top, "go tool pprof") else { return };
    let text = String::from_utf8_lossy(&top.stdout).into_owned();
    assert!(top.status.success(), "go tool pprof -top failed: {}\n{}", String::from_utf8_lossy(&top.stderr), text);
    assert!(text.contains("Type: busy"), "the default sample type is the busy time:\n{text}");
    // Own time is a path's total less its children's totals: hub_publish
    // 100 ms - (60 + 30 + 10) = 0, hub_fan_out 90 ms (two spans), queue_push
    // 10 ms, api_request 7 ms; the cumulative time of hub_publish is 100 ms.
    let line = |name: &str| {
        text.lines()
            .find(|l| l.trim_end().ends_with(name))
            .unwrap_or_else(|| panic!("no {name} row in:\n{text}"))
            .to_string()
    };
    assert!(line("hub_fan_out").trim_start().starts_with("90ms"), "{}", line("hub_fan_out"));
    assert!(line("queue_push").trim_start().starts_with("10ms"), "{}", line("queue_push"));
    assert!(line("api_request").trim_start().starts_with("7ms"), "{}", line("api_request"));
    assert!(line("hub_publish").contains("100ms"), "cumulative time of the parent: {}", line("hub_publish"));

    // The sample index switches to the span count.
    let counts = Command::new("go").args(["tool", "pprof", "-top", "-sample_index=count"]).arg(&path).output().unwrap();
    assert!(counts.status.success());
    let counts = String::from_utf8_lossy(&counts.stdout).into_owned();
    assert!(
        counts.lines().any(|l| l.trim_end().ends_with("hub_fan_out") && l.trim_start().starts_with('2')),
        "{counts}"
    );

    // -raw prints every sample's own stack and values.
    let raw = Command::new("go").args(["tool", "pprof", "-raw"]).arg(&path).output().unwrap();
    assert!(raw.status.success());
    let raw = String::from_utf8_lossy(&raw.stdout).into_owned();
    assert!(raw.contains("90000000"), "the fan-out sample's own nanoseconds:\n{raw}");
}

#[test]
#[ignore = "needs python with protobuf: run by the Linux job of the CI and by hand, see the module documentation"]
fn an_independent_protobuf_decoder_agrees() {
    let (_dir, path) = write_profile();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("decode_pprof.py");
    let run = ["python3", "python"]
        .iter()
        .map(|python| Command::new(python).arg("-I").arg(&script).arg(&path).output())
        .find(Result::is_ok)
        .unwrap_or_else(|| Command::new("python3").arg("-I").arg(&script).arg(&path).output());
    let Some(run) = tool_or_stop(run, "python with protobuf") else { return };
    let text = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    if !run.status.success() && String::from_utf8_lossy(&run.stderr).contains("No module named") {
        assert!(std::env::var_os("OXRTC_REQUIRE_PPROF_TOOLS").is_none(), "protobuf is required");
        eprintln!("not run: python has no protobuf module");
        return;
    }
    assert!(run.status.success(), "the decoder refused the profile: {}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(
        text,
        "types busy/nanoseconds,count/count\n\
         duration_nanos 30000000000\n\
         api_request 7000000 1\n\
         hub_fan_out;hub_publish 90000000 2\n\
         hub_publish 0 1\n\
         queue_push;hub_publish 10000000 1\n"
    );
}
