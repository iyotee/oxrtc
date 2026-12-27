//! Go's `regexp` dialect (RE2) on the `regex` crate: the two differ in a few
//! places a path pattern meets, found line by line by the corpus
//! (`tests/data/pattern_corpus.tsv`, MediaMTX 1.21.3's own validator).
//!
//! [`translate`] gives the text the `regex` crate must read to mean what Go
//! means, or refuses the pattern as Go refuses it:
//!
//! * `\d \w \s \b` are ASCII in Go and Unicode in Rust: `\d` is written
//!   `[0-9]`, `\w` `[0-9A-Za-z_]`, `\s` `[\t\n\f\r ]` (and their negations);
//! * `\Q...\E` quotes literally (Rust has no such escape), a `{` that does not
//!   start `{n}`, `{n,}` or `{n,m}` is a literal (Rust refuses it), `\p{^X}` is
//!   `\P{X}`, a `[` in a class is a literal (Rust opens a nested class), and
//!   `&&`, `~~` and `--` in a class are literals or an invalid range (Rust
//!   reads set operations);
//! * a named group is a plain group (we number groups and read no names): a
//!   name is `[0-9A-Za-z_]+`, repeated names and digits first are fine;
//! * octal escapes: `\101` and `\0` are characters, a single `\1` to `\7` is a
//!   back-reference and refused;
//! * refused as Go refuses them: the flags `u`, `x` and `R`, `\u` and `\U`
//!   escapes, the word-boundary forms `\<` and `\b{start}`, an unknown
//!   `[:name:]` class, a repetition count over 1000, repetitions that multiply
//!   over 1000, and `a**`.

use regex_syntax::ast::{
    self, AssertionKind, Ast, ClassPerlKind, ClassSet, ClassSetItem, ClassUnicodeKind, Flag, FlagsItemKind, GroupKind,
    HexLiteralKind, LiteralKind, RepetitionKind, RepetitionRange,
};

use super::pattern::{NEST_LIMIT, PatternError, REPEAT_LIMIT};

/// The POSIX class names RE2 knows.
const POSIX: [&str; 14] = [
    "alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space", "upper", "word",
    "xdigit",
];

/// Go's pattern as the `regex` crate must read it.
pub(super) fn translate(text: &str) -> Result<String, PatternError> {
    let rewritten = rewrite_syntax(text)?;
    let tree = ast::parse::ParserBuilder::new()
        .nest_limit(NEST_LIMIT)
        .octal(true)
        .build()
        .parse(&rewritten)
        .map_err(|_| PatternError::Invalid)?;
    let mut edits = Vec::new();
    visit(&tree, REPEAT_LIMIT, &mut edits)?;
    Ok(apply(&rewritten, edits))
}

/// Replaces `(start, end)` ranges of `text`, last first.
fn apply(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.0));
    let mut out = text.to_owned();
    for (start, end, with) in edits {
        if start <= end && out.is_char_boundary(start) && out.is_char_boundary(end) {
            out.replace_range(start..end, &with);
        }
    }
    out
}

/// The first pass, on the text: what the tree could not even be read for.
fn rewrite_syntax(text: &str) -> Result<String, PatternError> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + 8);
    let mut at = 0;
    let mut in_class = false;
    while let Some(&byte) = bytes.get(at) {
        let next = bytes.get(at + 1).copied();
        match byte {
            b'\\' => match next {
                None => return Err(PatternError::Invalid),
                Some(b'Q') if !in_class => {
                    let from = at + 2;
                    let rest = bytes.get(from..).unwrap_or_default();
                    let length = rest.windows(2).position(|pair| pair == b"\\E").unwrap_or(rest.len());
                    let literal = text.get(from..from + length).ok_or(PatternError::Invalid)?;
                    out.extend_from_slice(regex_syntax::escape(literal).as_bytes());
                    at = from + length + usize::from(length < rest.len()) * 2;
                }
                Some(letter @ (b'p' | b'P'))
                    if bytes.get(at + 2) == Some(&b'{') && bytes.get(at + 3) == Some(&b'^') =>
                {
                    out.extend_from_slice(if letter == b'p' { b"\\P{" } else { b"\\p{" });
                    at += 4;
                }
                // `\<` and `\>` are the characters in Go (a word boundary in Rust).
                Some(angle @ (b'<' | b'>')) => {
                    out.push(angle);
                    at += 2;
                }
                // The brace of `\p{L}` and `\x{41}` is no repetition.
                Some(letter @ (b'p' | b'P' | b'x')) if bytes.get(at + 2) == Some(&b'{') => {
                    out.extend_from_slice(&[b'\\', letter, b'{']);
                    at += 3;
                }
                Some(other) => {
                    out.extend_from_slice(&[b'\\', other]);
                    at += 2;
                    // `[\d-z]`: a dash after a class is a literal in Go.
                    if in_class
                        && matches!(other, b'd' | b'D' | b'w' | b'W' | b's' | b'S')
                        && bytes.get(at) == Some(&b'-')
                        && bytes.get(at + 1).is_some_and(|after| *after != b']')
                    {
                        out.extend_from_slice(b"\\-");
                        at += 1;
                    }
                }
            },
            b'(' if !in_class
                && bytes.get(at + 1) == Some(&b'?')
                && is_named_open(bytes.get(at + 2..).unwrap_or_default()) =>
            {
                // `(?P<name>` is `(`: groups are read by number.
                let from = at + 2 + usize::from(bytes.get(at + 2) == Some(&b'P')) + 1;
                let rest = bytes.get(from..).unwrap_or_default();
                let end = rest.iter().position(|b| *b == b'>').ok_or(PatternError::Invalid)?;
                let name = rest.get(..end).unwrap_or_default();
                if name.is_empty() || !name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                    return Err(PatternError::Invalid);
                }
                out.push(b'(');
                at = from + end + 1;
            }
            b'[' if in_class => {
                if next == Some(b':') {
                    let after = bytes.get(at + 2..).unwrap_or_default();
                    let end = after.windows(2).position(|pair| pair == b":]").ok_or(PatternError::Invalid)?;
                    let name =
                        std::str::from_utf8(after.get(..end).unwrap_or_default()).map_err(|_| PatternError::Invalid)?;
                    if !POSIX.contains(&name.strip_prefix('^').unwrap_or(name)) {
                        return Err(PatternError::Invalid);
                    }
                    out.extend_from_slice(bytes.get(at..at + 2 + end + 2).unwrap_or_default());
                    at += 2 + end + 2;
                } else {
                    out.extend_from_slice(b"\\[");
                    at += 1;
                }
            }
            b']' if in_class => {
                in_class = false;
                out.push(b']');
                at += 1;
            }
            b'&' | b'~' | b'-' if in_class && next == Some(byte) => {
                out.extend_from_slice(&[byte, b'\\', byte]);
                at += 2;
            }
            b'[' => {
                in_class = true;
                out.push(b'[');
                at += 1;
                if bytes.get(at) == Some(&b'^') {
                    out.push(b'^');
                    at += 1;
                }
                if bytes.get(at) == Some(&b']') {
                    out.extend_from_slice(b"\\]");
                    at += 1;
                }
            }
            b'{' if !in_class && !is_repeat(bytes.get(at..).unwrap_or_default()) => {
                out.extend_from_slice(b"\\{");
                at += 1;
            }
            other => {
                out.push(other);
                at += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| PatternError::Invalid)
}

/// Whether `rest` (after `(?`) opens a named group: `P<` or `<` that is no
/// look-behind.
fn is_named_open(rest: &[u8]) -> bool {
    let after = rest.strip_prefix(b"P<").or_else(|| rest.strip_prefix(b"<"));
    after.is_some_and(|tail| !matches!(tail.first(), Some(b'=' | b'!')))
}

/// Whether `rest` starts `{n}`, `{n,}` or `{n,m}`.
fn is_repeat(rest: &[u8]) -> bool {
    let Some(body) = rest.strip_prefix(b"{") else { return false };
    let Some(end) = body.iter().position(|b| *b == b'}') else { return false };
    let inside = body.get(..end).unwrap_or_default();
    let (low, high) = match inside.iter().position(|b| *b == b',') {
        Some(comma) => (inside.get(..comma).unwrap_or_default(), Some(inside.get(comma + 1..).unwrap_or_default())),
        None => (inside, None),
    };
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    digits(low) && high.is_none_or(|part| part.is_empty() || digits(part))
}

/// The second pass, on the tree: the edits Go's meaning asks and the
/// refusals.
fn visit(node: &Ast, budget: u32, edits: &mut Vec<(usize, usize, String)>) -> Result<(), PatternError> {
    match node {
        Ast::ClassPerl(class) => {
            let ascii = match (&class.kind, class.negated) {
                (ClassPerlKind::Digit, false) => "[0-9]",
                (ClassPerlKind::Digit, true) => "[^0-9]",
                (ClassPerlKind::Word, false) => "[0-9A-Za-z_]",
                (ClassPerlKind::Word, true) => "[^0-9A-Za-z_]",
                (ClassPerlKind::Space, false) => "[\\t\\n\\f\\r ]",
                (ClassPerlKind::Space, true) => "[^\\t\\n\\f\\r ]",
            };
            edits.push((class.span.start.offset, class.span.end.offset, ascii.to_owned()));
        }
        Ast::ClassBracketed(class) => visit_set(&class.kind, edits)?,
        Ast::Assertion(assertion) => match assertion.kind {
            AssertionKind::StartLine | AssertionKind::EndLine | AssertionKind::StartText | AssertionKind::EndText => {}
            AssertionKind::WordBoundary => {
                edits.push((assertion.span.start.offset, assertion.span.end.offset, "(?-u:\\b)".to_owned()))
            }
            AssertionKind::NotWordBoundary => {
                edits.push((assertion.span.start.offset, assertion.span.end.offset, "(?-u:\\B)".to_owned()))
            }
            _ => return Err(PatternError::Invalid),
        },
        Ast::Literal(literal) => match &literal.kind {
            // `\u0041` and `\U00000041` are Rust's; `\x41` and `\x{41}` are Go's too.
            LiteralKind::HexFixed(kind) | LiteralKind::HexBrace(kind) if !matches!(kind, HexLiteralKind::X) => {
                return Err(PatternError::Invalid);
            }
            // `\1` to `\7` alone is a back-reference in Go, which has none.
            LiteralKind::Octal if literal.span.end.offset - literal.span.start.offset == 2 && literal.c != '\0' => {
                return Err(PatternError::Invalid);
            }
            _ => {}
        },
        Ast::Flags(set) => check_flags(&set.flags)?,
        Ast::Group(group) => {
            match &group.kind {
                // Named groups were made plain by the first pass.
                GroupKind::CaptureName { .. } => return Err(PatternError::Invalid),
                GroupKind::NonCapturing(flags) => check_flags(flags)?,
                GroupKind::CaptureIndex(_) => {}
            }
            visit(&group.ast, budget, edits)?;
        }
        Ast::Repetition(repetition) => {
            if matches!(*repetition.ast, Ast::Repetition(_)) {
                return Err(PatternError::NestedRepeat);
            }
            let mut budget = budget;
            if let RepetitionKind::Range(range) = &repetition.op.kind {
                let (min, max) = match *range {
                    RepetitionRange::Exactly(n) => (n, Some(n)),
                    RepetitionRange::AtLeast(n) => (n, None),
                    RepetitionRange::Bounded(m, n) => (m, Some(n)),
                };
                if min > REPEAT_LIMIT || max.is_some_and(|n| n > REPEAT_LIMIT) {
                    return Err(PatternError::Repeat);
                }
                // Go's `repeatIsValid`: the counts of nested repetitions
                // multiply within 1000.
                let counted = max.unwrap_or(min);
                if counted > 0 {
                    if counted > budget {
                        return Err(PatternError::Repeat);
                    }
                    budget /= counted;
                }
            }
            visit(&repetition.ast, budget, edits)?;
        }
        Ast::Alternation(alternation) => {
            for ast in &alternation.asts {
                visit(ast, budget, edits)?;
            }
        }
        Ast::Concat(concat) => {
            for ast in &concat.asts {
                visit(ast, budget, edits)?;
            }
        }
        Ast::ClassUnicode(class) => check_unicode(&class.kind)?,
        Ast::Empty(_) | Ast::Dot(_) => {}
    }
    Ok(())
}

/// A class's items: `\d` and its kind are written as ranges in it.
fn visit_set(set: &ClassSet, edits: &mut Vec<(usize, usize, String)>) -> Result<(), PatternError> {
    match set {
        ClassSet::Item(item) => visit_item(item, edits),
        ClassSet::BinaryOp(op) => {
            visit_set(&op.lhs, edits)?;
            visit_set(&op.rhs, edits)
        }
    }
}

fn visit_item(item: &ClassSetItem, edits: &mut Vec<(usize, usize, String)>) -> Result<(), PatternError> {
    match item {
        ClassSetItem::Perl(class) => {
            let ranges = match (&class.kind, class.negated) {
                (ClassPerlKind::Digit, false) => "0-9",
                (ClassPerlKind::Digit, true) => "[^0-9]",
                (ClassPerlKind::Word, false) => "0-9A-Za-z_",
                (ClassPerlKind::Word, true) => "[^0-9A-Za-z_]",
                (ClassPerlKind::Space, false) => "\\t\\n\\f\\r ",
                (ClassPerlKind::Space, true) => "[^\\t\\n\\f\\r ]",
            };
            edits.push((class.span.start.offset, class.span.end.offset, ranges.to_owned()));
        }
        ClassSetItem::Unicode(class) => check_unicode(&class.kind)?,
        ClassSetItem::Bracketed(class) => visit_set(&class.kind, edits)?,
        ClassSetItem::Union(union) => {
            for item in &union.items {
                visit_item(item, edits)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Go knows `\pL`, `\p{Lu}`, `\p{Greek}` and `\p{Any}`; Rust also reads
/// `\p{Script=Greek}`, `\p{IsGreek}` and the binary properties. The first two
/// forms are refused; the binary properties stay a difference (D(B)).
fn check_unicode(kind: &ClassUnicodeKind) -> Result<(), PatternError> {
    match kind {
        ClassUnicodeKind::OneLetter(_) => Ok(()),
        ClassUnicodeKind::Named(name)
            if !(name.starts_with("Is") && name.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase())) =>
        {
            Ok(())
        }
        _ => Err(PatternError::Invalid),
    }
}

/// Go has the flags `i`, `m`, `s` and `U` (and `-`).
fn check_flags(flags: &ast::Flags) -> Result<(), PatternError> {
    let refused = |item: &ast::FlagsItem| {
        matches!(
            &item.kind,
            FlagsItemKind::Flag(flag)
                if !matches!(flag, Flag::CaseInsensitive | Flag::MultiLine | Flag::DotMatchesNewLine | Flag::SwapGreed)
        )
    };
    if flags.items.iter().any(refused) {
        return Err(PatternError::Invalid);
    }
    Ok(())
}
