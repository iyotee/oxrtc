//! Every pattern of `tests/data/pattern_corpus.tsv` (about 470, written by
//! `scripts/paths_corpus.py` from `mediamtx --validate-conf` of MediaMTX
//! 1.21.3, Go's own `regexp`): oxrtc accepts and refuses the same, apart from
//! the few lines listed here with their reason (decision D(B)).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "common/corpus.rs"]
mod corpus;

use oxrtc_core::paths::{PathPattern, PatternError};

/// What stays different, and why. Each entry is a pattern and the side that
/// differs: `Stricter` (oxrtc refuses what Go accepts) or `Looser` (the other
/// way round).
enum Difference {
    /// A bound of oxrtc's: compiled over 1 MiB (a Unicode class repeated many
    /// times: Go keeps a class as one instruction and takes it), or a pattern
    /// over 1024 bytes or 32 groups.
    Stricter(&'static str),
    /// Rust's dialect has it and Go's does not.
    Looser(&'static str),
}

const DIFFERENCES: &[(&str, Difference)] = &[
    ("(?)", Difference::Stricter("an empty flag group is no group in Rust's parser")),
    ("^\\p{Alphabetic}$", Difference::Looser("Rust reads Unicode's binary properties, Go only categories and scripts")),
    ("^\\p{White_Space}$", Difference::Looser("a binary property, as above")),
    ("^\\p{Emoji}$", Difference::Looser("a binary property, as above")),
    ("(?ii)a", Difference::Stricter("a flag given twice in one group is refused by Rust's parser")),
];

#[test]
fn oxrtc_reads_every_pattern_as_go_does() {
    let lines = corpus::read("pattern_corpus.tsv");
    assert!(lines.len() >= 400, "{} patterns", lines.len());
    let mut wrong = Vec::new();
    let mut bounded = 0;
    let mut listed_used = std::collections::BTreeSet::new();
    for line in &lines {
        let ours = PathPattern::compile(&line.text);
        // oxrtc's bounds, which Go does not have: 1024 bytes, 32 groups, 1 MiB
        // compiled (a Unicode class repeated hundreds of times: Go keeps a
        // class as one instruction), 250 levels of parentheses.
        let bound = matches!(ours, Err(PatternError::TooLong | PatternError::TooManyGroups | PatternError::TooBig))
            || (ours.is_err() && line.text.matches('(').count() > 250);
        if line.accepted && ours.is_err() && bound {
            bounded += 1;
            continue;
        }
        let listed = DIFFERENCES.iter().find(|(pattern, _)| *pattern == line.text);
        match (line.accepted, ours.is_ok(), listed) {
            (go, ours, None) if go == ours => {}
            (go, ours, Some((pattern, difference))) if go != ours => {
                match difference {
                    Difference::Stricter(reason) => {
                        assert!(go && !ours, "{pattern}");
                        eprintln!("stricter: {pattern} ({reason})");
                    }
                    Difference::Looser(reason) => {
                        assert!(!go && ours, "{pattern}");
                        eprintln!("looser: {pattern} ({reason})");
                    }
                }
                listed_used.insert(*pattern);
            }
            (go, ours, listed) => wrong.push(format!(
                "{:?}: Go {}, oxrtc {}{}",
                line.text,
                if go { "accepts" } else { "refuses" },
                if ours { "accepts" } else { "refuses" },
                if listed.is_some() { " (listed, but they agree)" } else { "" }
            )),
        }
    }
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
    assert!(bounded >= 10, "the corpus holds {bounded} patterns over a bound of oxrtc's");
    for (pattern, _) in DIFFERENCES {
        assert!(listed_used.contains(pattern), "{pattern:?} is listed and no longer differs");
    }
}

#[test]
fn the_corpus_covers_the_limits_and_the_constructs() {
    let lines = corpus::read("pattern_corpus.tsv");
    let has = |text: &str, accepted: bool| lines.iter().any(|l| l.text == text && l.accepted == accepted);
    assert!(has("^cam(\\d+)$", true));
    assert!(has("(?=a)", false));
    assert!(has("a{1000}", true) && has("a{1001}", false));
    assert!(has(&"(a)".repeat(33), true), "Go has no limit of groups; oxrtc's is listed in D(B)");
    assert!(lines.iter().filter(|l| l.accepted).count() > 250);
    assert!(lines.iter().filter(|l| !l.accepted).count() > 100);
}
