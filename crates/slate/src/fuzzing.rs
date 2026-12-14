//! The harness of the `slate_text` fuzz target and its stable property tests.

use std::time::{Duration, UNIX_EPOCH};

use crate::canvas::{Canvas, MAX_LINES, Rgb, layout};
use crate::template::{MAX_TEXT, Values, expand};

/// A template and a stream name, any bytes, through the expansion, the layout
/// and the raster: the text is at most 256 bytes of printable characters and
/// at most 4 lines, and nothing is drawn outside the visible picture.
///
/// The input is `[width, height, offset, name length, name..., template...]`.
pub fn slate_text(data: &[u8]) -> Result<(), String> {
    let (head, rest) = data.split_at_checked(4).unwrap_or((&[0, 0, 0, 0], &[]));
    let (width, height) =
        (16 + usize::from(*head.first().unwrap_or(&0)) * 3, 16 + usize::from(*head.get(1).unwrap_or(&0)) * 2);
    let offset = i32::from(*head.get(2).unwrap_or(&0)) * 8 - 600;
    let name_len = usize::from(*head.get(3).unwrap_or(&0)).min(rest.len());
    let (name, template) = rest.split_at(name_len);
    let name = String::from_utf8_lossy(name);
    let template = String::from_utf8_lossy(template);
    let values = Values {
        name: &name,
        cause: "away",
        since: UNIX_EPOCH + Duration::from_secs(u64::from(u32::MAX) / 2),
        now: UNIX_EPOCH
            + Duration::from_secs(u64::from(u32::MAX) / 2 + u64::from(u32::from(*head.get(3).unwrap_or(&0)) * 977)),
        utc_offset_minutes: offset,
    };
    let text = expand(&template, &values);
    if text.len() > MAX_TEXT {
        return Err(format!("{} bytes of text", text.len()));
    }
    if let Some(c) = text.chars().find(|c| c.is_control() && *c != '\n') {
        return Err(format!("control character {c:?} in the text"));
    }
    let laid = layout(&text, width, height);
    if laid.lines.len() > MAX_LINES || laid.lines.is_empty() || !(1..=16).contains(&laid.scale) {
        return Err(format!("{} lines at scale {}", laid.lines.len(), laid.scale));
    }
    let mut canvas = Canvas::new(width, height, Rgb::BACKGROUND).map_err(|e| e.to_string())?;
    let background = canvas.background();
    canvas.draw_layout(&laid, Rgb::TEXT);
    let (stride, coded_height) = (canvas.coded_width(), canvas.coded_height());
    for y in 0..coded_height {
        for x in 0..stride {
            if (x >= width || y >= height) && canvas.luma().get(y * stride + x) != Some(&background.y) {
                return Err(format!("pixel {x},{y} drawn outside the {width}x{height} picture"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_bytes_keep_the_text_and_the_picture_bounded(data in prop::collection::vec(any::<u8>(), 0..1500)) {
            prop_assert_eq!(slate_text(&data), Ok(()));
        }

        #[test]
        fn a_template_of_placeholders_and_words_does_too(
            sizes in (any::<u8>(), any::<u8>(), any::<u8>()),
            name in "[ -~é\n\u{1b}]{0,60}",
            template in "(%name|%since|%elapsed|%time|%cause|%%|%|[ a-zA-Zéü\n]){0,200}",
        ) {
            let mut data = vec![sizes.0, sizes.1, sizes.2, u8::try_from(name.len()).unwrap_or(255)];
            data.extend(name.bytes());
            data.extend(template.bytes());
            prop_assert_eq!(slate_text(&data), Ok(()));
        }
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/slate_text");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(slate_text(&bytes), Ok(()));
            seen += 1;
        }
        assert!(seen >= 4, "{seen} seeds");
    }
}
