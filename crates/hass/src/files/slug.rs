//! Home Assistant's entity id of a camera written in YAML: `camera.` and the
//! slug of its name.
//!
//! Home Assistant's `slugify` is `python-slugify` with `_` as separator: the
//! text is turned into ASCII (accents dropped, `ß` is `ss`...), lower-cased,
//! every run of anything that is not a letter or a digit becomes one `_`, the
//! ends are trimmed, an apostrophe counts as a separator, a comma between two
//! digits is dropped, and a name that gives nothing is `unknown`. Checked
//! against the real function for the names of `slug_tests.rs`.
//!
//! Only the Latin letters are transliterated here. A name with any other
//! letter (Cyrillic, Greek, Han...) has a slug this table cannot promise, and
//! [`slugify`] says so with nothing, so that no wrong entity id is ever offered.

/// Letters folded to ASCII by `python-slugify`'s transliteration, lower case.
const FOLDS: &[(&str, &str)] = &[
    ("àáâãäåāăąǎ", "a"),
    ("çćĉċč", "c"),
    ("ďđð", "d"),
    ("èéêëēĕėęě", "e"),
    ("ĝğġģ", "g"),
    ("ĥħ", "h"),
    ("ìíîïĩīĭįıǐ", "i"),
    ("ĵ", "j"),
    ("ķ", "k"),
    ("ĺļľŀł", "l"),
    ("ñńņňŉ", "n"),
    ("òóôõöøōŏőǒ", "o"),
    ("ŕŗř", "r"),
    ("śŝşš", "s"),
    ("ţťŧ", "t"),
    ("ùúûüũūŭůűųǔ", "u"),
    ("ŵ", "w"),
    ("ýÿŷ", "y"),
    ("źżž", "z"),
    ("ß", "ss"),
    ("æ", "ae"),
    ("œ", "oe"),
    ("þ", "th"),
    ("ĳ", "ij"),
];

/// The slug of `text` as Home Assistant computes it, or nothing when `text`
/// holds a letter this module does not transliterate.
pub fn slugify(text: &str) -> Option<String> {
    if text.is_empty() {
        return Some(String::new());
    }
    let mut folded = String::with_capacity(text.len());
    let mut previous: Option<char> = None;
    let chars: Vec<char> = text.chars().collect();
    for (at, ch) in chars.iter().copied().enumerate() {
        // `python-slugify` drops a comma that sits between two digits.
        if ch == ','
            && previous.is_some_and(|p| p.is_ascii_digit())
            && chars.get(at + 1).is_some_and(char::is_ascii_digit)
        {
            continue;
        }
        previous = Some(ch);
        if ch.is_ascii() {
            // An apostrophe is a separator (`Joe's` is `joe_s`); anything not
            // alphanumeric is, so the rest is folded to lower case.
            folded.push(ch.to_ascii_lowercase());
            continue;
        }
        for low in ch.to_lowercase() {
            if low.is_ascii() {
                folded.push(low);
            } else if is_combining(low) {
                // The accent of a decomposed letter: no letter of its own.
            } else if let Some((_, ascii)) = FOLDS.iter().find(|(set, _)| set.contains(low)) {
                folded.push_str(ascii);
            } else if is_separator_like(low) {
                folded.push(' ');
            } else {
                return None;
            }
        }
    }
    let mut slug = String::with_capacity(folded.len());
    let mut gap = false;
    for ch in folded.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('_');
            }
            gap = false;
            slug.push(ch);
        } else {
            gap = true;
        }
    }
    Some(if slug.is_empty() { "unknown".to_owned() } else { slug })
}

/// Combining marks (the accents of a decomposed letter).
fn is_combining(ch: char) -> bool {
    matches!(u32::from(ch), 0x0300..=0x036F)
}

/// Typographic spaces, dashes and quotes, which transliterate to punctuation.
fn is_separator_like(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x00A0 | 0x00AB | 0x00B7 | 0x00BB | 0x2000..=0x200B | 0x2010..=0x2015 | 0x2018..=0x201F | 0x2022 | 0x2026 | 0x3000
    )
}

/// `camera.<slug>`, or nothing when the slug is not certain.
pub fn camera_entity_id(name: &str) -> Option<String> {
    slugify(name).map(|slug| format!("camera.{slug}"))
}

#[cfg(test)]
#[path = "slug_tests.rs"]
mod tests;
