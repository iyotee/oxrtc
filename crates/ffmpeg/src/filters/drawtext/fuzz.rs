//! The harness of the `#drawtext=` reader, for the fuzz target `ffmpeg_drawtext`
//! (`fuzz/`) and the property tests: any value a source may carry is read or
//! refused without a panic, the same way twice; what is accepted is a filter in
//! which no `,` `;` `[` `]` is free to continue the graph, whose options are
//! all of the table, whose font is one of the list, and which reads back as
//! itself.

use super::{DrawText, FontSet, escape, keys};

/// The fonts of the harness: two files under the temporary directory (they
/// need not exist) and, from bit 0 of the flags, fontconfig.
fn fonts(fontconfig: bool) -> FontSet {
    let dir = std::env::temp_dir().join("oxrtc-fuzz-fonts");
    FontSet::new([dir.join("Arial.ttf"), dir.join("DejaVuSans.ttf")]).with_fontconfig(fontconfig)
}

/// The filter's body has no free delimiter: every `, ; [ ]` follows a backslash
/// that is not itself escaped, and the quote character is always escaped.
fn check_delimiters(body: &str) -> Result<(), String> {
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            ',' | ';' | '[' | ']' | '\'' => return Err(format!("a free {c:?} in the filter: {body:?}")),
            c if c.is_control() => return Err(format!("a control character in the filter: {body:?}")),
            _ => {}
        }
    }
    Ok(())
}

/// Why an accepted value is not safe to hand to FFmpeg, if it is not.
fn check_accepted(drawn: &DrawText, list: &FontSet) -> Result<(), String> {
    let filter = drawn.filter();
    let body = filter.strip_prefix("drawtext=").ok_or("the filter does not start with drawtext=")?;
    check_delimiters(body)?;
    let read = escape::decode_options(body).map_err(|e| format!("the filter does not read back: {e}: {filter:?}"))?;
    let written: Vec<(String, String)> = drawn.options().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    if read != written {
        return Err(format!("the filter reads back as {read:?}, not {written:?}"));
    }
    let mut font = 0;
    for (key, value) in drawn.options() {
        match key {
            "fontfile" => {
                font += 1;
                if !list.files().iter().any(|f| FontSet::argument(f) == value) {
                    return Err(format!("a font that is not in the list: {value:?}"));
                }
            }
            "font" => {
                font += 1;
                if !list.fontconfig() {
                    return Err(format!("a fontconfig family while fontconfig is off: {value:?}"));
                }
            }
            "text" => {}
            other if keys::find(other).is_some() => {}
            other => return Err(format!("an option that is not in the table: {other:?}")),
        }
        if value.chars().any(char::is_control) {
            return Err(format!("a control character in {key}"));
        }
    }
    if font != 1 || drawn.option("text").is_none() {
        return Err(format!("{font} fonts, or no text: {filter:?}"));
    }
    // The written filter is a value again, and gives the same filter.
    match DrawText::parse(body, list) {
        Ok(again) if again == *drawn => Ok(()),
        other => Err(format!("the written filter does not give itself back: {other:?}")),
    }
}

/// Reads the text of `data` (its first byte the flags: bit 0 allows fontconfig;
/// bytes that are not UTF-8 are replaced) as a `#drawtext=` value and checks
/// what it gives.
///
/// # Errors
///
/// The invariant that broke.
pub(crate) fn drawtext_bytes(data: &[u8]) -> Result<(), String> {
    let Some((flags, rest)) = data.split_first() else { return Ok(()) };
    let list = fonts(flags & 1 != 0);
    let value = String::from_utf8_lossy(rest);
    let first = DrawText::parse(&value, &list);
    if first != DrawText::parse(&value, &list) {
        return Err("two answers for the same value".into());
    }
    match first {
        Ok(drawn) => check_accepted(&drawn, &list),
        Err(error) => {
            let said = error.to_string();
            if said.is_empty() || said.chars().any(char::is_control) {
                return Err(format!("an error text that is empty or holds a control character: {said:?}"));
            }
            Ok(())
        }
    }
}
