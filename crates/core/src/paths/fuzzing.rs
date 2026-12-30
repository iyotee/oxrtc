//! Harnesses of the fuzz targets `path_pattern` and `path_template` (and of
//! their proptest twins in `fuzzing_tests.rs`): what a pattern, a name, a
//! template and a query may do to the server, whatever the bytes.

pub use super::table_fuzzing::{builds, table_bytes};
use super::{
    ClientPathName, MAX_EXPANSION_LEN, PathContext, PathPattern, StreamName, Template, rtsp_target,
    validate_stream_name,
};

/// `pattern NUL name`: the pattern is compiled within its bounds (1024 bytes,
/// 32 groups), matched against the name with work in the length of the name
/// whatever the pattern; its captures are pieces of the name, as many as its
/// groups; `is_match` and `captures` agree; and a pattern made only of
/// letters, `.`, `^`, `$` and `*` after a letter gives the answer of a naive
/// matcher.
pub fn pattern_bytes(data: &[u8]) -> Result<(), String> {
    let (pattern, name) = match data.iter().position(|b| *b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let (Ok(pattern), Ok(name)) = (std::str::from_utf8(pattern), std::str::from_utf8(name)) else { return Ok(()) };
    if let Ok(compiled) = PathPattern::compile(pattern) {
        if pattern.len() > super::MAX_PATTERN_BYTES || compiled.groups() > super::MAX_GROUPS {
            return Err("a pattern over its bounds was accepted".to_owned());
        }
        let found = compiled.captures(name);
        if found.is_some() != compiled.is_match(name) {
            return Err("is_match and captures disagree".to_owned());
        }
        if let Some(groups) = found {
            if groups.len() != compiled.groups() {
                return Err("captures are not as many as the groups".to_owned());
            }
            if groups.iter().any(|group| !name.contains(group.as_str())) {
                return Err("a capture is not a piece of the name".to_owned());
            }
        }
    }
    simple_agrees(pattern, name)
}

/// A pattern of the safe subset (`^`, `$`, letters, `.`, each letter or dot
/// optionally starred) against a naive matcher.
fn simple_agrees(pattern: &str, name: &str) -> Result<(), String> {
    let Some(items) = simple_items(pattern) else { return Ok(()) };
    if name.len() > 24 || items.body.len() > 12 || !name.is_ascii() {
        return Ok(());
    }
    let expected = naive(&items.body, name.as_bytes(), items.start, items.end);
    let got = PathPattern::compile(pattern).map_err(|e| format!("a simple pattern was refused: {e}"))?.is_match(name);
    if expected == got { Ok(()) } else { Err(format!("naive says {expected}, the engine says {got}")) }
}

struct Simple {
    start: bool,
    end: bool,
    /// (byte or `None` for any, starred)
    body: Vec<(Option<u8>, bool)>,
}

fn simple_items(pattern: &str) -> Option<Simple> {
    let mut text = pattern.as_bytes();
    let start = text.first() == Some(&b'^');
    if start {
        text = text.get(1..).unwrap_or_default();
    }
    let end = text.last() == Some(&b'$');
    if end {
        text = text.get(..text.len() - 1).unwrap_or_default();
    }
    let mut body = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let Some(&current) = text.get(i) else { break };
        let item = match current {
            b'.' => None,
            b if b.is_ascii_lowercase() => Some(b),
            _ => return None,
        };
        let starred = text.get(i + 1) == Some(&b'*');
        i += if starred { 2 } else { 1 };
        body.push((item, starred));
    }
    Some(Simple { start, end, body })
}

/// Naive backtracking, exponential in the stars: asked only of a short
/// subject and a short pattern (`simple_agrees` skips the others).
fn naive(body: &[(Option<u8>, bool)], name: &[u8], start: bool, end: bool) -> bool {
    let starts: Vec<usize> = if start { vec![0] } else { (0..=name.len()).collect() };
    starts.into_iter().any(|from| walk(body, name.get(from..).unwrap_or_default(), end))
}

fn walk(body: &[(Option<u8>, bool)], rest: &[u8], end: bool) -> bool {
    let Some((&(item, starred), tail)) = body.split_first() else { return !end || rest.is_empty() };
    let takes = |b: u8| match item {
        Some(want) => want == b,
        None => b != b'\n',
    };
    if starred {
        let mut taken = 0;
        loop {
            if walk(tail, rest.get(taken..).unwrap_or_default(), end) {
                return true;
            }
            match rest.get(taken) {
                Some(b) if takes(*b) => taken += 1,
                _ => return false,
            }
        }
    }
    match rest.split_first() {
        Some((b, after)) if takes(*b) => walk(tail, after, end),
        _ => false,
    }
}

/// `template NUL query NUL name NUL group NUL group ...` through
/// [`Template::parse`] and [`Template::expand`]: the output at most 4096
/// bytes; no `#`, control byte, space, backslash or non-ASCII byte beyond
/// those the template itself holds (so a query or a name adds none, and an
/// `#` of a query is `%23`); a `$MTX_QUERY` before any `?` refused when the
/// template is read; the same output twice; and, when no value needs
/// encoding, the output of MediaMTX's replacement from the highest group down.
pub fn template_bytes(data: &[u8]) -> Result<(), String> {
    let mut parts = data.split(|b| *b == 0).map(|part| String::from_utf8_lossy(part).into_owned());
    let template = parts.next().unwrap_or_default();
    let query = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    let groups: Vec<String> = parts.collect();

    let parsed = Template::parse(&template);
    if let (Err(_), true) = (&parsed, template.len() <= MAX_EXPANSION_LEN) {
        // Refused for a reason other than its length: only the query rule.
        let before_query = template.find("$MTX_QUERY").is_some_and(|at| !template[..at].contains('?'));
        if !before_query {
            return Err("a template of the right length was refused for no query before a `?`".to_owned());
        }
        return Ok(());
    }
    let Ok(parsed) = parsed else { return Ok(()) };
    if template.find("$MTX_QUERY").is_some_and(|at| !template[..at].contains('?')) {
        return Err("a $MTX_QUERY before any `?` was accepted".to_owned());
    }
    let context = PathContext::new(&name, groups.clone(), &query);
    let Ok(out) = parsed.expand(&context) else { return Ok(()) };
    if out.len() > MAX_EXPANSION_LEN {
        return Err("an expansion over 4096 bytes".to_owned());
    }
    let count = |text: &str, wanted: fn(char) -> bool| text.chars().filter(|c| wanted(*c)).count();
    for (what, wanted) in [
        ("#", (|c| c == '#') as fn(char) -> bool),
        ("a control character", char::is_control),
        ("a space", |c| c == ' '),
        ("a backslash", |c| c == '\\'),
        ("a non-ASCII character", |c| !c.is_ascii()),
    ] {
        if count(&out, wanted) > count(&template, wanted) {
            return Err(format!("a value added {what} to the output"));
        }
    }
    if parsed.expand(&context) != Ok(out.clone()) {
        return Err("two expansions differ".to_owned());
    }
    reference_agrees(&template, &out, &name, &query, &groups)
}

/// MediaMTX's replacement (`$G<n>` from the highest group down, then the
/// path and the query) when every value is made of the characters it keeps
/// whole and holds no `$`.
fn reference_agrees(template: &str, out: &str, name: &str, query: &str, groups: &[String]) -> Result<(), String> {
    let plain = |v: &str| v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'));
    let kept = groups.len().min(super::MAX_CAPTURES);
    if !(plain(name) && plain(query) && groups.iter().take(kept).all(|g| plain(g))) {
        return Ok(());
    }
    let mut want = template.to_owned();
    for n in (1..=kept).rev() {
        want = want.replace(&format!("$G{n}"), groups.get(n - 1).map_or("", String::as_str));
    }
    let want = want.replace("$MTX_PATH", name).replace("$MTX_QUERY", query);
    if want == out {
        Ok(())
    } else {
        Err("the output differs from the replacement from the highest group down".to_owned())
    }
}

/// Whether `name` is a stream name and, when it is made of a client's
/// characters, also a client path (the second implies the first).
pub fn name_bytes(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let stream = StreamName::parse(text);
    if stream.is_ok() != validate_stream_name(text).is_ok() {
        return Err("the type and the function disagree".to_owned());
    }
    if ClientPathName::parse(text).is_ok() && stream.is_err() {
        return Err("a client path is not a stream name".to_owned());
    }
    Ok(())
}

/// An RTSP request URI's path and query (`path NUL query`) read by
/// [`rtsp_target`]: no panic; a name that parses is a valid stream name with
/// no `..` segment and no control character; the same input gives the same
/// target; the control strip leaves a path that is shorter and is a prefix
/// of the original, and no trailing control is left when the strip is
/// applied until it gives nothing (it terminates).
pub fn target_bytes(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let (path, query) = text.split_once('\0').map_or((text, None), |(p, q)| (p, Some(q)));
    let Ok(target) = rtsp_target(path, query) else { return Ok(()) };
    if rtsp_target(path, query).as_ref() != Ok(&target) {
        return Err("two readings of the same URI differ".to_owned());
    }
    if target.query() != query.unwrap_or_default() {
        return Err("the query was changed".to_owned());
    }
    if target.path().starts_with('/') || target.path().ends_with('/') {
        return Err("a slash was left at an edge of the path".to_owned());
    }
    if let Ok(name) = target.stream_name() {
        let name = name.as_str();
        if name.split('/').any(|segment| segment == "..") || name.chars().any(char::is_control) {
            return Err("a stream name with a `..` segment or a control character".to_owned());
        }
        if name != target.path() {
            return Err("the name differs from the path".to_owned());
        }
    }
    let mut current = target.path().to_owned();
    let mut steps = 0usize;
    while let Some(head) = super::route::strip_control(&current).map(str::to_owned) {
        if head.len() >= current.len() || !current.starts_with(&head) {
            return Err("a control strip did not take a suffix off".to_owned());
        }
        current = head;
        steps += 1;
        if steps > current.len() + 1 {
            return Err("the control strip does not end".to_owned());
        }
    }
    Ok(())
}

/// A web route's path read by [`split_route_tail`]: no panic; the action is
/// one asked for; the name is never empty, holds no empty, `.` or `..`
/// segment, and does not overlap the action; joining the parts gives the path
/// back, so reading the joined path again gives the same parts.
///
/// [`split_route_tail`]: super::route::split_route_tail
pub fn route_tail_bytes(data: &[u8]) -> Result<(), String> {
    const ACTIONS: &[&str] = &["whip", "whep", "publish", "index.m3u8"];
    const SESSIONS: &[&str] = &["whip", "whep"];
    let Ok(path) = std::str::from_utf8(data) else { return Ok(()) };
    let Some(tail) = super::route::split_route_tail(path, ACTIONS, SESSIONS) else { return Ok(()) };
    if tail.name.split('/').any(|segment| matches!(segment, "" | "." | "..")) {
        return Err("a name with an empty or dot segment".to_owned());
    }
    let asked = if tail.id.is_some() { SESSIONS } else { ACTIONS };
    if !asked.contains(&tail.action) {
        return Err("an action nobody asked for".to_owned());
    }
    let joined = match tail.id {
        None => format!("/{}/{}", tail.name, tail.action),
        Some(id) if !matches!(id, "" | "." | "..") && !id.contains('/') => {
            format!("/{}/{}/{id}", tail.name, tail.action)
        }
        Some(_) => return Err("an id that is not one segment".to_owned()),
    };
    if joined != path {
        return Err("the parts do not make the path".to_owned());
    }
    Ok(())
}
