//! Records the Rust compiler that builds the crate, for the support bundle's
//! `versions.txt` (F21D4): a bug report says which compiler made the binary.

use std::process::Command;

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let version = Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map_or_else(|| "unknown".to_owned(), |text| text.trim().to_owned());
    // Not named OXRTC_*: cargo also sets a build script's variables when it runs a test or the
    // binary, and the configuration layer reads every OXRTC_* variable as a key.
    println!("cargo:rustc-env=BUILT_WITH_RUSTC={version}");
    println!("cargo:rerun-if-changed=build.rs");
}
