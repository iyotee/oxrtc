//! How a slate's text is cut into lines and how large it is drawn.

use crate::canvas::MAX_SCALE;
use crate::font::{CELL_H, CELL_W};
use crate::template::MAX_TEXT;

/// The grid, in pixels, a large text is drawn on: half a macroblock.
pub const GRID: usize = 8;

/// Most lines of text on a slate.
pub const MAX_LINES: usize = 4;

/// Text cut into lines and the scale of the font that fits them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The lines, at most [`MAX_LINES`].
    pub lines: Vec<String>,
    /// How many pixels a pixel of the font covers, 1 to 16.
    pub scale: usize,
}

/// Cuts `text` into lines for a picture of `width` x `height` and picks the
/// largest scale that fits: lines break at the text's own newlines, then at
/// spaces, then (for a word wider than the picture) anywhere. Text that does
/// not fit in [`MAX_LINES`] lines at scale 1 ends in `...`.
pub fn layout(text: &str, width: usize, height: usize) -> Layout {
    let target = (height / (CELL_H * 12)).clamp(1, MAX_SCALE);
    let usable_w = width.saturating_mul(9) / 10;
    let usable_h = height.saturating_mul(8) / 10;
    // From the height where the text is near the grid's size, a font pixel is a whole number of
    // grid squares, so that the H.264 slate codes a letter in a few bytes (`h264/dc.rs`).
    let on_grid = [2 * GRID, GRID].into_iter().filter(|&scale| target >= 6 && scale <= target + 2);
    for scale in on_grid.chain((1..=target).rev()) {
        let columns = (usable_w / (CELL_W * scale)).max(1);
        let lines = wrap(text, columns);
        let block = lines.len() * CELL_H * scale + lines.len().saturating_sub(1) * 2 * scale;
        if lines.len() <= MAX_LINES && block <= usable_h {
            return Layout { lines, scale };
        }
    }
    let columns = (usable_w / CELL_W).max(1);
    let mut lines = wrap(text, columns);
    if lines.len() > MAX_LINES {
        lines.truncate(MAX_LINES);
        if let Some(last) = lines.last_mut() {
            let keep = last.chars().count().saturating_sub(3).min(columns.saturating_sub(3));
            *last = last.chars().take(keep).chain("...".chars()).collect();
        }
    }
    Layout { lines, scale: 1 }
}

/// Greedy wrap of `text` at `columns` characters a line.
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.chars().take(MAX_TEXT * 4).collect::<String>().split('\n') {
        let mut line = String::new();
        let mut len = 0usize;
        for word in paragraph.split(' ').filter(|w| !w.is_empty()) {
            let mut word: Vec<char> = word.chars().collect();
            while word.len() > columns {
                if len > 0 {
                    lines.push(std::mem::take(&mut line));
                    len = 0;
                }
                lines.push(word.drain(..columns).collect());
            }
            if len > 0 && len + 1 + word.len() > columns {
                lines.push(std::mem::take(&mut line));
                len = 0;
            }
            if len > 0 {
                line.push(' ');
                len += 1;
            }
            len += word.len();
            line.extend(word);
        }
        lines.push(line);
    }
    while lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Canvas, Rgb};

    #[test]
    fn text_wraps_at_words_and_the_scale_follows_the_picture() {
        let laid = layout("camera garden is not answering", 1280, 720);
        assert_eq!(laid.scale, 8);
        assert_eq!(laid.lines, ["camera garden is not", "answering"]);
        let small = layout("camera garden is not answering", 320, 180);
        assert_eq!(small.scale, 1);
        assert!(small.lines.len() <= MAX_LINES);
        assert_eq!(layout("", 640, 360).lines, [""]);
    }

    #[test]
    fn large_text_is_a_whole_number_of_grid_squares_and_starts_on_one() {
        for (width, height, scale) in [(1280, 720, 8), (1920, 1080, 8), (2560, 1440, 8), (3840, 2160, 16)] {
            assert_eq!(layout("STREAM IS OFFLINE\n3 min 05 s", width, height).scale, scale, "{width}x{height}");
        }
        assert_eq!(layout("STREAM IS OFFLINE", 640, 360).scale, 3, "a small picture keeps its size of text");
        // Too long for the grid's size: smaller, and no longer on the grid.
        assert!(layout(&"word ".repeat(50), 1280, 720).scale < GRID);
        let mut canvas = Canvas::new(1280, 720, Rgb::BACKGROUND).unwrap();
        canvas.draw_text("STREAM IS OFFLINE\n3 min 05 s", Rgb(0xF0, 0xF0, 0xF0));
        for y in (0..720).step_by(GRID) {
            for x in (0..1280).step_by(GRID) {
                let value = canvas.luma()[y * 1280 + x];
                let square = (0..GRID).all(|dy| (0..GRID).all(|dx| canvas.luma()[(y + dy) * 1280 + x + dx] == value));
                assert!(square, "the square at ({x}, {y}) is not one colour");
            }
        }
    }

    #[test]
    fn a_word_wider_than_the_picture_is_broken_and_four_lines_is_the_most() {
        let laid = layout(&"x".repeat(200), 320, 180);
        assert!(laid.lines.len() <= MAX_LINES);
        assert!(laid.lines.last().is_some_and(|l| l.ends_with("...")));
        let many = layout("a\nb\nc\nd\ne\nf", 1280, 720);
        assert_eq!(many.lines.len(), MAX_LINES);
    }
}
