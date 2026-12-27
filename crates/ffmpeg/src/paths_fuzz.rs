//! The harness of the file check, for the fuzz target `ffmpeg_paths` and its
//! proptest twins: any text, under either platform's rules, is refused or is a
//! regular file under the root, handed over as `file:` and its canonical path,
//! never an option, and resolved the same way a second time.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::paths::{check_file_as, check_text, contains, plain};

/// The root of the harness: made once, with files whose names look like what
/// they must not be taken for, and a second directory beside it that no root names.
fn root() -> Result<&'static Path, String> {
    static DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = std::env::temp_dir().join(format!("oxrtc-fuzz-paths-{}", std::process::id()));
        let made = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(base.join("root").join("sub"))?;
            std::fs::create_dir_all(base.join("other"))?;
            for name in
                ["root/a.mp4", "root/-b.mp4", "root/sp ace.mp4", "root/sub/c.mp4", "root/100%.mp4", "other/x.mp4"]
            {
                std::fs::write(base.join(name), b"x")?;
            }
            Ok(())
        })();
        made.and_then(|()| std::fs::canonicalize(base.join("root")))
            .map(plain)
            .map_err(|e| format!("the harness's directory: {e}"))
    })
    .as_ref()
    .map(PathBuf::as_path)
    .map_err(Clone::clone)
}

/// Checks `data` (its first byte the flags: bit 0 reads the text by Windows'
/// rules) and the invariants of the answer.
pub(crate) fn paths_bytes(data: &[u8]) -> Result<(), String> {
    let Some((flags, rest)) = data.split_first() else { return Ok(()) };
    let root = root()?;
    let windows = flags & 1 != 0;
    let text = String::from_utf8_lossy(rest);
    let roots = [root.to_owned()];
    let first = check_file_as(&text, &roots, windows);
    if first != check_file_as(&text, &roots, windows) {
        return Err("two answers for the same text".into());
    }
    let file = match first {
        Err(error) => {
            let said = error.to_string();
            if said.is_empty() || said.chars().any(char::is_control) {
                return Err(format!("an error text that is empty or holds a control character: {said:?}"));
            }
            return Ok(());
        }
        Ok(file) => file,
    };
    let argument = file.argument();
    let Some(path_text) = argument.strip_prefix("file:") else {
        return Err(format!("an argument that does not start with file: {argument:?}"));
    };
    if path_text.starts_with('-') || path_text.chars().any(char::is_control) || Path::new(path_text) != file.path() {
        return Err(format!(
            "an argument that is an option, holds a control character or is not the path: {argument:?}"
        ));
    }
    if text.starts_with('-') || check_text(&text, windows).is_err() {
        return Err(format!("accepted a text its own rules refuse: {text:?}"));
    }
    if !file.path().is_absolute() || !file.path().is_file() || !contains(root, file.path(), cfg!(windows)) {
        return Err(format!("a path that is not a regular file under the root: {:?}", file.path()));
    }
    if file.path().components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("a path with .. left in it: {:?}", file.path()));
    }
    file.recheck(&roots).map_err(|e| format!("a file that does not resolve to itself: {e}"))?;
    let shown = format!("{file:?}");
    if shown.chars().any(char::is_control) {
        return Err(format!("a debug text with a control character: {shown:?}"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "paths_fuzz_tests.rs"]
mod tests;
