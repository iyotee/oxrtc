//! The native sampler is in the binary only when the build asked for it
//! (F21D3): a default or release build carries no `pprof`, none of its signal
//! handler and none of the strings it brings, checked on the built file.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use memchr::memmem;

/// The marker `oxrtc-diag`'s backend writes into the log at start, and a
/// message that only the `pprof` crate holds.
const MARKER: &[u8] = b"oxrtc-diag native sampler backend: pprof";
const PPROF_ERROR: &[u8] = b"create profiler error";

#[test]
fn the_binary_holds_the_native_sampler_if_and_only_if_the_feature_is_on() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_oxrtc")).expect("the built binary is readable");
    let on = cfg!(all(unix, feature = "profiling-sampler"));
    assert_eq!(memmem::find(&binary, MARKER).is_some(), on, "the backend's marker");
    assert_eq!(memmem::find(&binary, PPROF_ERROR).is_some(), on, "a string of the pprof crate");
}

#[test]
fn a_native_sampler_asked_of_a_build_without_one_is_refused_by_check_with_the_reason() {
    let dir = std::env::temp_dir().join(format!("oxrtc-sampler-binary-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("oxrtc.yaml");
    std::fs::write(
        &config,
        "api:\n  listen: 127.0.0.1:0\n  token: t\nprofiling:\n  enabled: true\n  allow_unauthenticated: true\n  sampler: native\n",
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_oxrtc"))
        .arg("--check")
        .arg(&config)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    if cfg!(all(unix, feature = "profiling-sampler")) {
        assert_eq!(out.status.code(), Some(0), "a build with the sampler accepts it: {text}");
    } else {
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains("profiling.sampler is native") && text.contains("profiling.sampler: spans"), "{text}");
    }
}
