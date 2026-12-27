//! The JSON Schema of the configuration file (F22KY2): the committed
//! `docs/oxrtc.schema.json` is the generator's output, `oxrtc --schema`
//! prints it, and every YAML example of the documents validates against it
//! (the real-validator proofs - the `jsonschema` library, the YAML language
//! server - are `scripts/check_schema.py` and `scripts/check_schema_lsp.mjs`).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::PathBuf;
use std::process::Command;

use oxrtc_api::config::schema::{SCHEMA_ID, schema_text};

fn committed_path() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "docs", "oxrtc.schema.json"].iter().collect()
}

fn committed() -> String {
    // A Windows checkout has CRLF line ends (`core.autocrlf`): read as the repository stores it.
    std::fs::read_to_string(committed_path()).unwrap_or_default().replace("\r\n", "\n")
}

/// Rewritten by running with `OXRTC_BLESS_SCHEMA=1`, never silently.
#[test]
fn the_committed_schema_is_current() {
    let made = schema_text();
    if std::env::var_os("OXRTC_BLESS_SCHEMA").is_some() {
        std::fs::write(committed_path(), &made).unwrap();
        return;
    }
    assert!(
        committed() == made,
        "docs/oxrtc.schema.json is not what the key registry makes: run this test with OXRTC_BLESS_SCHEMA=1 and commit the file"
    );
}

#[test]
fn the_committed_file_names_its_own_address() {
    let text = committed();
    assert!(text.contains(&format!("\"$id\": \"{SCHEMA_ID}\"")), "the $id");
    assert!(text.contains("\"$schema\": \"http://json-schema.org/draft-07/schema#\""));
}

#[test]
fn the_binary_prints_the_schema_and_exits() {
    let out = Command::new(env!("CARGO_BIN_EXE_oxrtc")).arg("--schema").output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert_eq!(String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n"), committed());
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
}
