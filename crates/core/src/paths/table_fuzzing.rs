//! Harness of the fuzz target `path_table` (and its proptest twin in
//! `fuzzing_tests.rs`): a table made of entries drawn from a grammar, and
//! names, whatever the bytes.
//!
//! The bytes are not text: they are the choices of a generator (how many
//! entries, which key, which source, which names), so that almost every input
//! builds a table worth checking instead of dying in the first parser.

use super::{ClientPathName, EntryChange, PathDefaults, PathKey, PathPartial, PathPattern, PathTable, Secret};

/// The credential every generated source carries: it must appear in no error.
const SECRET: &str = "s3cr3t-9f2a";

struct Choices<'a> {
    data: &'a [u8],
    at: usize,
}

impl Choices<'_> {
    fn pick(&mut self, n: usize) -> usize {
        let byte = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        usize::from(byte) % n.max(1)
    }

    fn from<'b>(&mut self, items: &[&'b str]) -> &'b str {
        items.get(self.pick(items.len())).copied().unwrap_or("")
    }
}

fn key(c: &mut Choices<'_>) -> String {
    match c.pick(10) {
        0 => "all_others".to_owned(),
        1..=4 => {
            let atoms =
                ["a", "b", "c", ".", "\\d", "(a)", "(b|c)", "([a-c]+)", "(.*)", "x?", "[a-c]", "\\w", "/", "(?i)"];
            let mut text = String::from("~");
            if c.pick(2) == 0 {
                text.push('^');
            }
            for _ in 0..=c.pick(4) {
                text.push_str(c.from(&atoms));
            }
            if c.pick(2) == 0 {
                text.push('$');
            }
            text
        }
        _ => {
            let mut text = String::new();
            for _ in 0..=c.pick(4) {
                text.push_str(c.from(&["a", "b", "c", "/", "_", "-", ".", "1", " ", ":"]));
            }
            text
        }
    }
}

fn entry(c: &mut Choices<'_>) -> PathPartial {
    let sources = [
        "",
        "rtsp://u:S@cam/$G1",
        "rtsp://u:S@$G1/x",
        "rtsp://u:S@cam/$MTX_PATH?$MTX_QUERY",
        "rtsp://u:S@cam/$G2",
        "rtsp://u:S@cam/$MTX_QUERY",
        "rtsp://u:S@cam/fixed",
        "ffmpeg:$G1",
    ];
    let text = c.from(&sources).replace('S', SECRET);
    PathPartial {
        source: (!text.is_empty()).then(|| Secret::new(text)),
        on_demand: match c.pick(3) {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        },
        max_readers: (c.pick(3) == 0).then(|| u32::try_from(c.pick(5)).unwrap_or(0)),
        ..PathPartial::default()
    }
}

fn names(c: &mut Choices<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..=c.pick(8) {
        let mut name = String::new();
        for _ in 0..=c.pick(6) {
            name.push_str(c.from(&["a", "b", "c", "/", "_", "-", ".", "1", "2", " ", ":", "x", "A", "é"]));
        }
        out.push(name);
    }
    out
}

fn generate(data: &[u8]) -> (Vec<(String, PathPartial)>, Vec<String>) {
    let mut c = Choices { data, at: 0 };
    let mut entries: Vec<(String, PathPartial)> = Vec::new();
    for _ in 0..c.pick(17) {
        let key = key(&mut c);
        let partial = entry(&mut c);
        entries.push((key, partial));
    }
    (entries, names(&mut c))
}

/// Whether `data` generates at least two entries a table keeps (the generator
/// is worth its bytes only when many inputs do).
pub fn builds(data: &[u8]) -> bool {
    let defaults = PathDefaults::default();
    let generated = generate(data).0;
    let mut kept = 0;
    let mut entries = Vec::new();
    for item in generated {
        entries.push(item);
        if PathTable::build(&defaults, &entries).is_ok() {
            kept += 1;
        } else {
            entries.pop();
        }
    }
    kept >= 2
}

/// Builds a table from the choices in `data` and checks it: an error never
/// holds a credential; the entry `find` returns is the one a naive linear
/// reading of the MediaMTX rule gives (an exact name, else the patterns in the
/// byte order of their text, the first that matches, else the alias, and only
/// a [`ClientPathName`] reaches a pattern); `find` is deterministic, its
/// captures are the pattern's own; a table against itself changes nothing,
/// against nothing removes every entry, and from nothing adds every entry.
pub fn table_bytes(data: &[u8]) -> Result<(), String> {
    let (generated, names) = generate(data);
    let defaults = PathDefaults::default();
    // One entry after the other: the ones the table refuses are dropped (each
    // refusal is checked), so that what is left is a table worth asking.
    let mut kept: Vec<(String, PathPartial)> = Vec::new();
    for item in generated {
        kept.push(item);
        if let Err(error) = PathTable::build(&defaults, &kept) {
            if format!("{error} {error:?}").contains(SECRET) {
                return Err("a table error shows a credential".to_owned());
            }
            kept.pop();
        }
    }
    let Ok(table) = PathTable::build(&defaults, &kept) else { return Err("kept entries do not build".to_owned()) };
    for (_, found) in table.entries().map(|e| (e.text(), format!("{:?}", e.conf()))) {
        if found.contains(SECRET) {
            return Err("a configuration's Debug shows a credential".to_owned());
        }
    }
    for name in &names {
        let first = table.find(name).map(|f| (f.entry().text().to_owned(), f.captures().to_vec()));
        let again = table.find(name).map(|f| (f.entry().text().to_owned(), f.captures().to_vec()));
        if first != again {
            return Err("find is not deterministic".to_owned());
        }
        let want = naive(&table, name);
        match (&first, &want) {
            (Ok((ours, captures)), Some((theirs, expected))) if ours == theirs && captures == expected => {}
            (Err(_), None) => {}
            _ => return Err(format!("find differs from the linear reading for a name of {} bytes", name.len())),
        }
    }
    let same = PathTable::diff(&table, &table.clone());
    if !same.is_noop() || same.entries.len() != table.len() {
        return Err("a table against itself changes something".to_owned());
    }
    let Ok(empty) = PathTable::empty(&defaults) else { return Err("the empty table was refused".to_owned()) };
    if PathTable::diff(&table, &empty).count(EntryChange::Removed) != table.len()
        || PathTable::diff(&empty, &table).count(EntryChange::Added) != table.len()
    {
        return Err("a table against nothing does not remove every entry".to_owned());
    }
    Ok(())
}

/// The linear reading of the rule over the entries of the table: the key text
/// and the captures, `None` when no entry serves `name`.
fn naive(table: &PathTable, name: &str) -> Option<(String, Vec<String>)> {
    let mut all = table.entries().collect::<Vec<_>>();
    if let Some(exact) = all.iter().find(|e| matches!(e.key(), PathKey::Exact(n) if n == name)) {
        return Some((exact.text().to_owned(), Vec::new()));
    }
    ClientPathName::parse(name).ok()?;
    all.sort_by(|a, b| a.text().cmp(b.text()));
    for entry in &all {
        if let PathKey::Pattern(pattern) = entry.key() {
            let fresh = PathPattern::parse(&format!("~{}", pattern.as_str())).ok()?;
            if let Some(captures) = fresh.captures(name) {
                return Some((entry.text().to_owned(), captures));
            }
        }
    }
    all.iter().find(|e| matches!(e.key(), PathKey::AllOthers)).map(|e| (e.text().to_owned(), Vec::new()))
}
