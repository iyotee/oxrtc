//! The expressions a filter option takes (`scale=iw/2:-2`,
//! `crop=iw:ih*0.8`, `setpts=PTS-STARTPTS`), checked against a small grammar
//! instead of passed on: numbers, names (`iw`, `PTS`), `+ - * /`, parentheses
//! and a handful of one-argument functions. There is no `,` (it would end the
//! filter), no quote, no backslash and no way to name a file.

/// Longest expression, in bytes.
const MAX_BYTES: usize = 64;
/// Deepest nesting of parentheses and calls.
const MAX_DEPTH: usize = 6;
/// The functions of one argument an expression may call.
const FUNCTIONS: [&str; 7] = ["trunc", "round", "floor", "ceil", "abs", "sqrt", "not"];

/// Whether `text` is an expression of the grammar; the error says what is wrong.
pub(super) fn check(text: &str) -> Result<(), &'static str> {
    if text.is_empty() {
        return Err("an expression is empty");
    }
    if text.len() > MAX_BYTES {
        return Err("an expression is at most 64 characters");
    }
    let bytes = text.as_bytes();
    let mut at = 0;
    expression(bytes, &mut at, 0)?;
    if at != bytes.len() {
        return Err("unexpected character in the expression");
    }
    Ok(())
}

fn expression(bytes: &[u8], at: &mut usize, depth: usize) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Err("the expression is nested too deep");
    }
    loop {
        term(bytes, at, depth)?;
        match bytes.get(*at) {
            Some(b'+' | b'-' | b'*' | b'/') => *at += 1,
            _ => return Ok(()),
        }
    }
}

fn term(bytes: &[u8], at: &mut usize, depth: usize) -> Result<(), &'static str> {
    let mut signs = 0;
    while matches!(bytes.get(*at), Some(b'+' | b'-')) {
        *at += 1;
        signs += 1;
        if signs > 2 {
            return Err("too many signs in a row");
        }
    }
    match bytes.get(*at) {
        Some(b'(') => {
            *at += 1;
            expression(bytes, at, depth + 1)?;
            close(bytes, at)
        }
        Some(b) if b.is_ascii_digit() || *b == b'.' => number(bytes, at),
        Some(b) if b.is_ascii_alphabetic() || *b == b'_' => {
            let start = *at;
            while bytes.get(*at).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                *at += 1;
            }
            let name = std::str::from_utf8(bytes.get(start..*at).unwrap_or_default()).unwrap_or_default();
            if bytes.get(*at) == Some(&b'(') {
                if !FUNCTIONS.contains(&name) {
                    return Err("a function that is not offered (trunc, round, floor, ceil, abs, sqrt, not)");
                }
                *at += 1;
                expression(bytes, at, depth + 1)?;
                close(bytes, at)?;
            }
            Ok(())
        }
        _ => Err("an operand is missing in the expression"),
    }
}

fn close(bytes: &[u8], at: &mut usize) -> Result<(), &'static str> {
    if bytes.get(*at) == Some(&b')') {
        *at += 1;
        Ok(())
    } else {
        Err("a parenthesis is not closed in the expression")
    }
}

fn number(bytes: &[u8], at: &mut usize) -> Result<(), &'static str> {
    let start = *at;
    let mut dots = 0;
    while let Some(b) = bytes.get(*at) {
        match b {
            b'0'..=b'9' => {}
            b'.' => dots += 1,
            _ => break,
        }
        *at += 1;
    }
    if dots > 1 || *at - start > 12 || (*at - start == 1 && dots == 1) {
        return Err("a number of the expression is malformed");
    }
    Ok(())
}
