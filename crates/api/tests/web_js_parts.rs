//! The pure half of the publish page's JavaScript (`whip_parts.js`), run by Node with no
//! browser: the offer reorder the page falls back on when a browser's transceivers have no
//! `setCodecPreferences`, on written cases and 20000 generated offers (see
//! `tests/browser/whip_parts.mjs`). Skipped, and passed, where Node is not installed; CI's
//! runners have it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn the_offer_reorder_holds_on_written_and_generated_offers() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/whip_parts.mjs");
    assert!(script.exists(), "{}", script.display());
    let run = match Command::new("node").arg(&script).stdin(Stdio::null()).output() {
        Ok(run) => run,
        Err(error) => {
            eprintln!("node is not installed ({error}): skipped");
            return;
        }
    };
    let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "whip_parts.mjs failed:\n{said}");
    assert!(said.contains("20000 generated offers hold"), "{said}");
}
