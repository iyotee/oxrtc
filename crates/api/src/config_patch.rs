//! A stream (or a preload) set or removed in the configuration file's text,
//! every other line kept as it is (comments included), as go2rtc's `PUT` and
//! `DELETE /api/streams` and `/api/preload` write its file. Only a block-style
//! map of the section (`streams:`, `preload:`) is edited in place; anything else
//! (`streams: {...}`, a file that is not a map) is left to the caller, which
//! writes the parsed tree instead.
//!
//! [`patch_section_value`] is the same kind of edit, generalised to any
//! top-level section and a single scalar key: what a vendor cloud's
//! `TokenStore` (`oxrtc_core::token_store`, F28 cld1, D89) writes a rotated
//! credential under — the vendor's own top-level section (`wyze:`,
//! `xiaomi:`... as go2rtc names them), never `vendors:` (that section is
//! `vendors.<name>.base_url` only, C-ENDPOINT, a different concern).

use serde_norway::{Mapping, Value};

/// The line ending the file uses.
fn ending(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Spaces before a line's first other character.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_blank_or_comment(line: &str) -> bool {
    let rest = line.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// The key of a `key: ...` line (quotes taken off), when it is one.
fn key_of(line: &str) -> Option<&str> {
    let rest = line.trim();
    let end = rest
        .char_indices()
        .find(|(i, c)| {
            *c == ':' && rest.get(i + 1..).is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
        })?
        .0;
    let key = rest.get(..end)?.trim_end();
    let unquoted = key
        .strip_prefix('"')
        .and_then(|k| k.strip_suffix('"'))
        .or_else(|| key.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')))
        .unwrap_or(key);
    Some(unquoted)
}

/// A YAML double-quoted scalar of `text`.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `key` as a YAML mapping key: bare when it reads back as the same string
/// (`refresh_token`), double-quoted otherwise (`"1234567"` is a string key,
/// bare it would parse as a number; `"true"`, `"null"`, `"a: b"` the same).
fn key_text(key: &str) -> String {
    let plain = key.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let reserved = ["true", "false", "null", "yes", "no", "on", "off", "y", "n", "nan", "inf"];
    if plain && !reserved.iter().any(|word| key.eq_ignore_ascii_case(word)) { key.to_owned() } else { quoted(key) }
}

/// A scalar read as the text YAML wrote it as: a string, or a number or a
/// boolean (`1234567`, `true`) that a hand-written file may carry where a
/// string was meant (go2rtc's `xiaomi:` section is keyed by a numeric user id).
pub(crate) fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Whether the mapping key `candidate` is `key` ([`scalar_text`]).
pub(crate) fn same_key(candidate: &Value, key: &str) -> bool {
    scalar_text(candidate).as_deref() == Some(key)
}

/// `entry` with `key` set to `value`, a key that only reads differently
/// (`1234567` as a number) replaced rather than kept beside it.
pub(crate) fn with_value(mut entry: Mapping, key: &str, value: &str) -> Mapping {
    let old: Vec<Value> = entry.keys().filter(|k| same_key(k, key)).cloned().collect();
    for k in old {
        entry.remove(&k);
    }
    entry.insert(Value::from(key), Value::from(value));
    entry
}

/// What an entry of a section holds: a stream's sources, or a preload's query.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Entry<'a> {
    /// `streams:`: a list of sources.
    Sources(&'a [String]),
    /// `preload:`: a query, one scalar.
    Text(&'a str),
}

impl Entry<'_> {
    /// The value the entry parses to.
    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Sources(sources) => Value::Sequence(sources.iter().map(|s| Value::from(s.as_str())).collect()),
            Self::Text(text) => Value::from(*text),
        }
    }
}

/// The lines of one entry: `name:` and its sources as a list, go2rtc's form,
/// or `name: "query"`.
fn entry(name: &str, value: Entry<'_>, at: usize, eol: &str) -> String {
    let pad = " ".repeat(at);
    match value {
        Entry::Sources(sources) => {
            let mut out = format!("{pad}{name}:{eol}");
            for source in sources {
                out.push_str(&format!("{pad}  - {}{eol}", quoted(source)));
            }
            out
        }
        Entry::Text(text) => format!("{pad}{name}: {}{eol}", quoted(text)),
    }
}

/// The parsed file split into what is not `section:` and the section's map.
fn split(value: Value, section: &str) -> Option<(Mapping, Mapping)> {
    let mut root = match value {
        Value::Mapping(root) => root,
        Value::Null => Mapping::new(),
        _ => return None,
    };
    let entries = match root.remove(section) {
        None | Some(Value::Null) => Mapping::new(),
        Some(Value::Mapping(entries)) => entries,
        Some(_) => return None,
    };
    Some((root, entries))
}

/// Whether `out` is `text` with that one stream set or removed and nothing
/// else changed, as both parse: a line that only looks like a key (inside a
/// quoted scalar that runs over several lines) is never edited.
fn verified(text: &str, out: &str, section: &str, name: &str, value: Option<Entry<'_>>) -> bool {
    let (Ok(before), Ok(after)) = (serde_norway::from_str::<Value>(text), serde_norway::from_str::<Value>(out)) else {
        return false;
    };
    let (Some((rest, mut expected)), Some((rest_after, entries_after))) =
        (split(before, section), split(after, section))
    else {
        return false;
    };
    match value {
        Some(value) => {
            expected.insert(Value::from(name), value.value());
        }
        None => {
            expected.remove(name);
        }
    }
    rest == rest_after && expected == entries_after
}

/// `text` with stream `name` set to `sources` (`Some`) or removed (`None`):
/// `None` back when the file's `streams:` is not a block map this can edit,
/// or when the edit would change anything else (checked on the parsed text).
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn patch_stream(text: &str, name: &str, sources: Option<&[String]>) -> Option<String> {
    patch_entry(text, "streams", name, sources.map(Entry::Sources))
}

/// [`patch_stream`] for any section: `preload:`'s entries are queries.
pub(crate) fn patch_entry(text: &str, section: &str, name: &str, value: Option<Entry<'_>>) -> Option<String> {
    let out = edit(text, section, name, value)?;
    verified(text, &out, section, name, value).then_some(out)
}

fn edit(text: &str, section: &str, name: &str, value: Option<Entry<'_>>) -> Option<String> {
    let eol = ending(text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = lines.iter().position(|line| !line.starts_with([' ', '\t', '#']) && key_of(line) == Some(section));
    let Some(header) = header else {
        // No section: added at the end, as go2rtc adds it.
        let Some(value) = value else { return Some(text.to_owned()) };
        let mut out = text.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&format!("{section}:{eol}"));
        out.push_str(&entry(name, value, 2, eol));
        return Some(out);
    };
    // `streams:` with nothing after it but a comment: a block map follows.
    let after = lines.get(header)?.trim_end().split_once(':').map_or("", |(_, rest)| rest).trim();
    if !(after.is_empty() || after.starts_with('#')) {
        return None;
    }
    let end = lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, line)| !is_blank_or_comment(line) && indent(line) == 0)
        .map_or(lines.len(), |(i, _)| i);
    let children = lines.get(header + 1..end)?;
    let at = children.iter().find(|line| !is_blank_or_comment(line)).map_or(2, |line| indent(line));
    if at == 0 || children.iter().any(|line| line.starts_with('\t')) {
        return None;
    }
    let found =
        children.iter().position(|line| !is_blank_or_comment(line) && indent(line) == at && key_of(line) == Some(name));
    let mut out: String = lines.get(..header + 1)?.concat();
    if !out.ends_with('\n') {
        out.push_str(eol);
    }
    match found {
        Some(start) => {
            // The entry: its line and what is indented deeper under it.
            let mut last = start;
            for (i, line) in children.iter().enumerate().skip(start + 1) {
                if is_blank_or_comment(line) && line.trim().is_empty() {
                    continue;
                }
                if indent(line) <= at {
                    break;
                }
                last = i;
            }
            out.push_str(&children.get(..start)?.concat());
            if let Some(value) = value {
                out.push_str(&entry(name, value, at, eol));
            }
            out.push_str(&children.get(last + 1..)?.concat());
        }
        None => {
            let Some(value) = value else { return Some(text.to_owned()) };
            // After the last entry's lines, before the blank lines and
            // comments that lead into the next section.
            let tail = children.iter().rposition(|line| !is_blank_or_comment(line)).map_or(0, |i| i + 1);
            out.push_str(&children.get(..tail)?.concat());
            if !out.ends_with('\n') {
                out.push_str(eol);
            }
            out.push_str(&entry(name, value, at, eol));
            out.push_str(&children.get(tail..)?.concat());
        }
    }
    out.push_str(&lines.get(end..)?.concat());
    Some(out)
}

/// `text` with `<section>.<key>` set to `value`: `None` when `<section>:`
/// (or an entry already there) is not a block map this can edit, or when the
/// edit would change anything else (checked on the parsed text, as
/// [`patch_stream`] checks). `section` is a top-level key of its own, never
/// nested under another section.
pub(crate) fn patch_section_value(text: &str, section: &str, key: &str, value: &str) -> Option<String> {
    let out = edit_section_value(text, section, key, value)?;
    verified_section_value(text, &out, section, key, value).then_some(out)
}

/// Whether `out` is `text` with `section.key` set to `value` and nothing
/// else changed, as both parse.
fn verified_section_value(text: &str, out: &str, section: &str, key: &str, value: &str) -> bool {
    let (Ok(before), Ok(after)) = (serde_norway::from_str::<Value>(text), serde_norway::from_str::<Value>(out)) else {
        return false;
    };
    let mut root = match before {
        Value::Mapping(m) => m,
        Value::Null => Mapping::new(),
        _ => return false,
    };
    let entry = match root.get(section) {
        Some(Value::Mapping(m)) => m.clone(),
        Some(Value::Null) | None => Mapping::new(),
        Some(_) => return false,
    };
    let entry = with_value(entry, key, value);
    root.insert(Value::from(section), Value::Mapping(entry));
    after == Value::Mapping(root)
}

fn edit_section_value(text: &str, section: &str, key: &str, value: &str) -> Option<String> {
    let eol = ending(text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = lines.iter().position(|line| !line.starts_with([' ', '\t', '#']) && key_of(line) == Some(section));
    let Some(header) = header else {
        // No section: added at the end.
        let mut out = text.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&format!("{}:{eol}  {}: {}{eol}", key_text(section), key_text(key), quoted(value)));
        return Some(out);
    };
    // `<section>:` with nothing after it but a comment: a block map follows.
    let after = lines.get(header)?.trim_end().split_once(':').map_or("", |(_, rest)| rest).trim();
    if !(after.is_empty() || after.starts_with('#')) {
        return None;
    }
    let end = lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, line)| !is_blank_or_comment(line) && indent(line) == 0)
        .map_or(lines.len(), |(i, _)| i);
    let children = lines.get(header + 1..end)?;
    let at = children.iter().find(|line| !is_blank_or_comment(line)).map_or(2, |line| indent(line));
    if at == 0 || children.iter().any(|line| line.starts_with('\t')) {
        return None;
    }
    let found =
        children.iter().position(|line| !is_blank_or_comment(line) && indent(line) == at && key_of(line) == Some(key));
    let pad = " ".repeat(at);
    let mut out: String = lines.get(..header + 1)?.concat();
    if !out.ends_with('\n') {
        out.push_str(eol);
    }
    match found {
        Some(start) => {
            // The entry: its line and what is indented deeper under it (a
            // key this build never writes itself, but a hand-edited file
            // may hold one; it is replaced along with the scalar).
            let mut last = start;
            for (i, line) in children.iter().enumerate().skip(start + 1) {
                if is_blank_or_comment(line) && line.trim().is_empty() {
                    continue;
                }
                if indent(line) <= at {
                    break;
                }
                last = i;
            }
            out.push_str(&children.get(..start)?.concat());
            out.push_str(&format!("{pad}{}: {}{eol}", key_text(key), quoted(value)));
            out.push_str(&children.get(last + 1..)?.concat());
        }
        None => {
            // After the last entry's lines, before the blank lines and
            // comments that lead into the next section.
            let tail = children.iter().rposition(|line| !is_blank_or_comment(line)).map_or(0, |i| i + 1);
            out.push_str(&children.get(..tail)?.concat());
            if !out.ends_with('\n') {
                out.push_str(eol);
            }
            out.push_str(&format!("{pad}{}: {}{eol}", key_text(key), quoted(value)));
            out.push_str(&children.get(tail..)?.concat());
        }
    }
    out.push_str(&lines.get(end..)?.concat());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(text: &str) -> Vec<(String, Vec<String>)> {
        crate::config::parse(text).map(|(c, _)| c.streams).unwrap_or_default()
    }

    const FILE: &str = "# top\napi:\n  token: t\nstreams:\n  # the camera\n  cam: rtsp://a/x # inline\n  two:\n    - rtsp://b/y\n    # a note\n    - rtsp://c/z\n\n# about logs\nlog:\n  level: info\n";

    #[test]
    fn an_entry_is_replaced_in_place_and_every_comment_kept() {
        let out = patch_stream(FILE, "cam", Some(&["rtsp://d/w#timeout=5".to_owned()])).unwrap_or_default();
        assert!(
            out.contains("# top\n")
                && out.contains("  # the camera\n")
                && out.contains("    # a note\n")
                && out.contains("# about logs\n"),
            "{out}"
        );
        assert!(out.contains("  cam:\n    - \"rtsp://d/w#timeout=5\"\n  two:\n"), "{out}");
        let names: Vec<_> = streams(&out).into_iter().map(|(n, s)| (n, s.len())).collect();
        assert_eq!(names, [("cam".to_owned(), 1), ("two".to_owned(), 2)]);
        assert_eq!(streams(&out)[0].1, ["rtsp://d/w#timeout=5"]);
    }

    #[test]
    fn an_entry_is_added_after_the_last_and_removed_with_its_lines() {
        let added = patch_stream(FILE, "new", Some(&["rtsp://e/v".to_owned(), "ffmpeg:new#audio=opus".to_owned()]))
            .unwrap_or_default();
        assert!(
            added.contains(
                "    - rtsp://c/z\n  new:\n    - \"rtsp://e/v\"\n    - \"ffmpeg:new#audio=opus\"\n\n# about logs\n"
            ),
            "{added}"
        );
        assert_eq!(streams(&added).len(), 3);
        let removed = patch_stream(&added, "two", None).unwrap_or_default();
        assert!(
            !removed.contains("rtsp://b/y") && !removed.contains("# a note") && removed.contains("  # the camera\n"),
            "{removed}"
        );
        let names: Vec<_> = streams(&removed).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["cam", "new"]);
        assert_eq!(patch_stream(&removed, "absent", None).as_deref(), Some(removed.as_str()));
    }

    #[test]
    fn a_file_without_streams_gets_the_section_and_crlf_is_kept() {
        let out = patch_stream("api:\r\n  token: t", "cam", Some(&["rtsp://a/x".to_owned()])).unwrap_or_default();
        assert_eq!(out, "api:\r\n  token: t\r\nstreams:\r\n  cam:\r\n    - \"rtsp://a/x\"\r\n");
        assert_eq!(streams(&out)[0].1, ["rtsp://a/x"]);
    }

    #[test]
    fn a_crlf_file_is_edited_in_place() {
        let text = FILE.replace('\n', "\r\n");
        let out = patch_stream(&text, "cam", None).unwrap_or_default();
        assert_eq!(out.matches("streams:").count(), 1, "{out}");
        assert!(!out.contains("rtsp://a/x") && out.contains("# a note\r\n"), "{out}");
        assert_eq!(streams(&out).len(), 1);
    }

    /// The fuzz target's crash of 2026-11-24 (CI's run 45380915394): a quoted
    /// value running over several lines holds `streams:` at the start of a
    /// line, which the line editor took for the section, changing `api.listen`.
    #[test]
    fn a_line_inside_a_quoted_value_is_never_taken_for_the_section() {
        let text = "api:\n  listen: \"127.0.0.1:1api:\r\n  to84# top\napi:\n  token: t\nstreams:\n  # the camera\n  cam: rtsp://a/x # inline\n  two:\n    - rtsr://b/y\n    # a \"\n  username: \"u\"\n  password: \"p\"\n  local_auth: true\nstreams:\nen: tnote\n  \r  ";
        let set = ["rtsp://u:p@a/x#timeout=5".to_owned()];
        if let Some(out) = patch_stream(text, "cam", Some(&set)) {
            let listen = |t: &str| crate::config::parse(t).map(|(c, _)| c.api.listen).ok();
            assert_eq!(listen(&out), listen(text), "{out:?}");
        }
    }

    #[test]
    fn what_is_not_a_block_map_is_left_to_the_caller() {
        assert_eq!(patch_stream("streams: {cam: rtsp://a/x}\n", "cam", None), None);
    }

    fn preloads(text: &str) -> Vec<(String, String)> {
        crate::config::parse(text).map(|(c, _)| c.preload).unwrap_or_default()
    }

    const WITH_PRELOAD: &str = "# top\nstreams:\n  cam: rtsp://a/x\n\n# held from the start\npreload:\n  # the first\n  cam: video\n  two:\n\nlog:\n  level: info\n";

    #[test]
    fn a_preload_is_set_in_place_added_and_removed_with_every_comment_kept() {
        let set =
            patch_entry(WITH_PRELOAD, "preload", "cam", Some(Entry::Text("video=h264&audio=opus"))).unwrap_or_default();
        assert!(
            set.contains("# held from the start\npreload:\n  # the first\n  cam: \"video=h264&audio=opus\"\n  two:\n"),
            "{set}"
        );
        assert_eq!(preloads(&set)[0], ("cam".to_owned(), "video=h264&audio=opus".to_owned()));
        let added = patch_entry(&set, "preload", "new", Some(Entry::Text(""))).unwrap_or_default();
        assert!(added.contains("  two:\n  new: \"\"\n\nlog:\n"), "{added}");
        assert_eq!(preloads(&added).len(), 3);
        let removed = patch_entry(&added, "preload", "cam", None).unwrap_or_default();
        assert!(!removed.contains("video=h264") && removed.contains("  # the first\n"), "{removed}");
        assert_eq!(preloads(&removed).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["two", "new"]);
        // Nothing of streams: moved.
        assert_eq!(streams(&removed), streams(WITH_PRELOAD));
        assert_eq!(patch_entry(&removed, "preload", "absent", None).as_deref(), Some(removed.as_str()));
    }

    #[test]
    fn a_file_with_no_preload_gets_the_section_at_its_end() {
        let out = patch_entry("api:\r\n  token: t", "preload", "cam", Some(Entry::Text("video"))).unwrap_or_default();
        assert_eq!(out, "api:\r\n  token: t\r\npreload:\r\n  cam: \"video\"\r\n");
        assert_eq!(preloads(&out), [("cam".to_owned(), "video".to_owned())]);
    }

    #[test]
    fn a_flow_style_preload_is_left_to_the_caller() {
        assert_eq!(patch_entry("preload: {cam: video}\n", "preload", "cam", None), None);
    }

    #[test]
    fn a_source_with_quotes_and_backslashes_is_written_as_it_reads() {
        let source = "rtsp://u:p\"a\\b@c/x".to_owned();
        let out = patch_stream(FILE, "cam", Some(std::slice::from_ref(&source))).unwrap_or_default();
        assert_eq!(streams(&out)[0].1, [source]);
    }

    fn vendor_value(text: &str, section: &str, key: &str) -> Option<String> {
        let tree: Value = serde_norway::from_str(text).ok()?;
        tree.get(section)?.get(key)?.as_str().map(str::to_owned)
    }

    #[test]
    fn a_section_with_no_file_entry_yet_is_created() {
        let out = patch_section_value("api:\n  token: t\n", "wyze", "api_key", "k-1").unwrap_or_default();
        assert_eq!(out, "api:\n  token: t\nwyze:\n  api_key: \"k-1\"\n");
        assert_eq!(vendor_value(&out, "wyze", "api_key"), Some("k-1".to_owned()));
    }

    #[test]
    fn an_existing_key_is_replaced_in_place_and_every_comment_kept() {
        let text =
            "# top\nwyze:\n  # an account\n  api_key: old\n  api_id: id-1\n\n# about logs\nlog:\n  level: info\n";
        let out = patch_section_value(text, "wyze", "api_key", "new").unwrap_or_default();
        assert!(out.contains("# top\n") && out.contains("  # an account\n") && out.contains("# about logs\n"), "{out}");
        assert_eq!(vendor_value(&out, "wyze", "api_key"), Some("new".to_owned()));
        assert_eq!(vendor_value(&out, "wyze", "api_id"), Some("id-1".to_owned()));
    }

    #[test]
    fn a_new_key_is_added_after_the_section_s_last_entry() {
        let text = "wyze:\n  api_key: k\n\nlog:\n  level: info\n";
        let out = patch_section_value(text, "wyze", "refresh_token", "r-1").unwrap_or_default();
        assert!(out.contains("  api_key: k\n  refresh_token: \"r-1\"\n\nlog:\n"), "{out}");
        assert_eq!(vendor_value(&out, "wyze", "refresh_token"), Some("r-1".to_owned()));
    }

    #[test]
    fn one_section_is_never_touched_by_another_s_write() {
        let text = "wyze:\n  api_key: k\nxiaomi:\n  token: x\n";
        let out = patch_section_value(text, "wyze", "api_key", "k2").unwrap_or_default();
        assert_eq!(vendor_value(&out, "xiaomi", "token"), Some("x".to_owned()));
    }

    #[test]
    fn a_section_value_crlf_file_is_edited_in_place() {
        let out = patch_section_value("wyze:\r\n  api_key: k\r\n", "wyze", "api_key", "k2").unwrap_or_default();
        assert_eq!(out, "wyze:\r\n  api_key: \"k2\"\r\n");
    }

    #[test]
    fn a_section_that_is_not_a_block_map_is_left_to_the_caller() {
        assert_eq!(patch_section_value("wyze: {api_key: k}\n", "wyze", "api_key", "k2"), None);
    }

    #[test]
    fn a_numeric_key_is_written_quoted_and_replaces_the_number_a_hand_written_file_holds() {
        // go2rtc's `xiaomi:` is keyed by a numeric user id.
        let fresh = patch_section_value("api:\n  token: t\n", "xiaomi", "1234567", "V1:abc").unwrap_or_default();
        assert_eq!(fresh, "api:\n  token: t\nxiaomi:\n  \"1234567\": \"V1:abc\"\n");
        assert_eq!(vendor_value(&fresh, "xiaomi", "1234567"), Some("V1:abc".to_owned()));
        let by_hand = "# mine\nxiaomi:\n  1234567: V1:old\n  other: x\n";
        let out = patch_section_value(by_hand, "xiaomi", "1234567", "V1:new").unwrap_or_default();
        assert!(out.starts_with("# mine\n"), "{out}");
        assert!(out.contains("  other: x\n"), "{out}");
        assert_eq!(vendor_value(&out, "xiaomi", "1234567"), Some("V1:new".to_owned()));
        assert_eq!(out.matches("1234567").count(), 1, "the old number key is replaced, not kept beside: {out}");
    }

    #[test]
    fn a_key_that_reads_as_a_boolean_or_a_null_is_quoted_too() {
        for key in ["true", "NO", "null", "on", "a b", "1e3", "-x", ""] {
            let out = patch_section_value("api:\n  t: 1\n", "ring", key, "v").unwrap_or_default();
            assert_eq!(vendor_value(&out, "ring", key), Some("v".to_owned()), "{key:?}: {out}");
        }
    }

    #[test]
    fn a_value_with_quotes_and_backslashes_is_written_as_it_reads() {
        let value = "r\"a\\b".to_owned();
        let out = patch_section_value("wyze:\n  api_key: k\n", "wyze", "refresh_token", &value).unwrap_or_default();
        assert_eq!(vendor_value(&out, "wyze", "refresh_token"), Some(value));
    }
}
