//! The slate's picture: a bounded 4:2:0 canvas (luma and two chroma planes,
//! limited range, BT.709) and the text laid out on it.
//!
//! The planes are padded to whole macroblocks (16 x 16) so that the H.264
//! writer reads the picture as the coded picture it will code; the padding is
//! background. Every size is checked before the first allocation, and every
//! pixel written is bounds-checked: nothing is drawn outside the canvas.

use crate::font::{self, CELL_H, CELL_W};
use crate::template::MAX_TEXT;

/// Widest canvas, in pixels (8K).
pub const MAX_WIDTH: usize = 8192;

/// Tallest canvas, in pixels (8K).
pub const MAX_HEIGHT: usize = 4320;

/// Smallest side of a canvas, in pixels: one macroblock.
pub const MIN_SIDE: usize = 16;

/// Most lines of text on a slate.
pub const MAX_LINES: usize = 4;

/// The largest scale of the font (a cell is `7 x scale` pixels wide).
const MAX_SCALE: usize = 16;

/// Why a canvas cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CanvasError {
    /// A side under [`MIN_SIDE`] or a canvas over [`MAX_WIDTH`] x [`MAX_HEIGHT`].
    #[error("canvas of {width}x{height}: sides must be 16 to 8192 x 4320")]
    Size {
        /// The width asked.
        width: usize,
        /// The height asked.
        height: usize,
    },
    /// A colour that is not `#rrggbb` (or `#rgb`).
    #[error("colour must be #rrggbb")]
    Colour,
}

/// A colour in the display's own RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// A colour as the video carries it: limited-range BT.709 Y'CbCr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Yuv {
    /// Luma, 16 to 235.
    pub y: u8,
    /// Blue difference, 16 to 240.
    pub u: u8,
    /// Red difference, 16 to 240.
    pub v: u8,
}

impl Rgb {
    /// The background a slate has when nothing else is said: a neutral dark
    /// grey, `#202020`.
    pub const BACKGROUND: Rgb = Rgb(0x20, 0x20, 0x20);
    /// The text colour a slate has when nothing else is said: `#f0f0f0`.
    pub const TEXT: Rgb = Rgb(0xF0, 0xF0, 0xF0);

    /// Parses `#rrggbb` or `#rgb` (upper or lower case).
    pub fn parse(text: &str) -> Result<Self, CanvasError> {
        let hex = text.strip_prefix('#').ok_or(CanvasError::Colour)?;
        let digit = |c: u8| char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok());
        let bytes = hex.as_bytes();
        match bytes {
            [r1, r2, g1, g2, b1, b2] => {
                let pair = |a: &u8, b: &u8| Some(digit(*a)? << 4 | digit(*b)?);
                match (pair(r1, r2), pair(g1, g2), pair(b1, b2)) {
                    (Some(r), Some(g), Some(b)) => Ok(Rgb(r, g, b)),
                    _ => Err(CanvasError::Colour),
                }
            }
            [r, g, b] => match (digit(*r), digit(*g), digit(*b)) {
                (Some(r), Some(g), Some(b)) => Ok(Rgb(r * 17, g * 17, b * 17)),
                _ => Err(CanvasError::Colour),
            },
            _ => Err(CanvasError::Colour),
        }
    }

    /// The same colour as limited-range BT.709 Y'CbCr (ITU-R BT.709-6, table
    /// 3: Y' = 0.2126 R' + 0.7152 G' + 0.0722 B', Cb = (B' - Y') / 1.8556,
    /// Cr = (R' - Y') / 1.5748, scaled to 219 and 224 levels).
    pub fn to_yuv(self) -> Yuv {
        let (r, g, b) = (f64::from(self.0) / 255.0, f64::from(self.1) / 255.0, f64::from(self.2) / 255.0);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let level = |value: f64| value.round().clamp(0.0, 255.0) as u8;
        Yuv {
            y: level(16.0 + 219.0 * luma),
            u: level(128.0 + 224.0 * (b - luma) / 1.8556),
            v: level(128.0 + 224.0 * (r - luma) / 1.5748),
        }
    }
}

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
    for scale in (1..=target).rev() {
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

/// A picture of three planes, padded to whole macroblocks.
#[derive(Debug, Clone)]
pub struct Canvas {
    width: usize,
    height: usize,
    coded_width: usize,
    coded_height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    background: Yuv,
}

impl Canvas {
    /// A canvas of `width` x `height` pixels filled with `background`. The
    /// planes are `width` and `height` rounded up to a multiple of 16.
    pub fn new(width: usize, height: usize, background: Rgb) -> Result<Self, CanvasError> {
        if !(MIN_SIDE..=MAX_WIDTH).contains(&width) || !(MIN_SIDE..=MAX_HEIGHT).contains(&height) {
            return Err(CanvasError::Size { width, height });
        }
        let (coded_width, coded_height) = (width.div_ceil(16) * 16, height.div_ceil(16) * 16);
        let bg = background.to_yuv();
        let chroma = coded_width / 2 * (coded_height / 2);
        Ok(Self {
            width,
            height,
            coded_width,
            coded_height,
            y: vec![bg.y; coded_width * coded_height],
            u: vec![bg.u; chroma],
            v: vec![bg.v; chroma],
            background: bg,
        })
    }

    /// The picture's width, in pixels.
    pub fn width(&self) -> usize {
        self.width
    }

    /// The picture's height, in pixels.
    pub fn height(&self) -> usize {
        self.height
    }

    /// The coded width (a multiple of 16): the luma stride.
    pub fn coded_width(&self) -> usize {
        self.coded_width
    }

    /// The coded height (a multiple of 16).
    pub fn coded_height(&self) -> usize {
        self.coded_height
    }

    /// The background colour, as drawn.
    pub fn background(&self) -> Yuv {
        self.background
    }

    /// The luma plane, `coded_width` x `coded_height`.
    pub fn luma(&self) -> &[u8] {
        &self.y
    }

    /// The Cb plane, half the coded size each way.
    pub fn cb(&self) -> &[u8] {
        &self.u
    }

    /// The Cr plane, half the coded size each way.
    pub fn cr(&self) -> &[u8] {
        &self.v
    }

    /// Paints one pixel and its chroma sample; outside the coded picture it
    /// does nothing.
    fn put(&mut self, x: usize, y: usize, colour: Yuv) {
        if x >= self.coded_width || y >= self.coded_height {
            return;
        }
        if let Some(luma) = self.y.get_mut(y * self.coded_width + x) {
            *luma = colour.y;
        }
        let at = (y / 2) * (self.coded_width / 2) + x / 2;
        if let Some(cb) = self.u.get_mut(at) {
            *cb = colour.u;
        }
        if let Some(cr) = self.v.get_mut(at) {
            *cr = colour.v;
        }
    }

    /// Draws `text` centred, in `colour`, laid out by [`layout`].
    pub fn draw_text(&mut self, text: &str, colour: Rgb) {
        let laid = layout(text, self.width, self.height);
        self.draw_layout(&laid, colour);
    }

    /// Draws an already laid-out text, centred.
    pub fn draw_layout(&mut self, laid: &Layout, colour: Rgb) {
        let ink = colour.to_yuv();
        let scale = laid.scale.clamp(1, MAX_SCALE);
        let pitch = (CELL_H + 2) * scale;
        let count = laid.lines.len().min(MAX_LINES);
        let block = (count * CELL_H + count.saturating_sub(1) * 2) * scale;
        let top = self.height.saturating_sub(block) / 2;
        for (row, line) in laid.lines.iter().take(MAX_LINES).enumerate() {
            let chars = line.chars().count().min(self.width / (CELL_W * scale) + 1);
            let left = self.width.saturating_sub(chars * CELL_W * scale) / 2;
            for (column, c) in line.chars().take(chars).enumerate() {
                let origin_x = left + column * CELL_W * scale;
                let origin_y = top + row * pitch;
                for (gy, bits) in font::glyph(c).iter().enumerate() {
                    for gx in 0..CELL_W {
                        if bits >> (CELL_W - 1 - gx) & 1 == 1 {
                            self.block(origin_x + gx * scale, origin_y + gy * scale, scale, ink);
                        }
                    }
                }
            }
        }
    }

    /// Fills the rectangle at (`x`, `y`) of `width` x `height` pixels with
    /// `colour`, clipped to the visible picture.
    pub fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, colour: Rgb) {
        let ink = colour.to_yuv();
        for row in y..y.saturating_add(height).min(self.height) {
            for column in x..x.saturating_add(width).min(self.width) {
                self.put(column, row, ink);
            }
        }
    }

    /// A `size` x `size` square of ink, clipped to the visible picture.
    fn block(&mut self, x: usize, y: usize, size: usize, ink: Yuv) {
        for dy in 0..size {
            for dx in 0..size {
                if x + dx < self.width && y + dy < self.height {
                    self.put(x + dx, y + dy, ink);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_convert_to_limited_range_bt709() {
        assert_eq!(Rgb(0, 0, 0).to_yuv(), Yuv { y: 16, u: 128, v: 128 });
        assert_eq!(Rgb(255, 255, 255).to_yuv(), Yuv { y: 235, u: 128, v: 128 });
        assert_eq!(Rgb(255, 0, 0).to_yuv(), Yuv { y: 63, u: 102, v: 240 });
        assert_eq!(Rgb(0, 0, 255).to_yuv(), Yuv { y: 32, u: 240, v: 118 });
        assert_eq!(Rgb(0x20, 0x20, 0x20).to_yuv(), Yuv { y: 43, u: 128, v: 128 });
    }

    #[test]
    fn colours_parse_as_hex() {
        assert_eq!(Rgb::parse("#ff8000"), Ok(Rgb(255, 128, 0)));
        assert_eq!(Rgb::parse("#F80"), Ok(Rgb(255, 136, 0)));
        for bad in ["ff8000", "#ff80", "#gg0000", "", "#", "#ff80000", "#é00000"] {
            assert_eq!(Rgb::parse(bad), Err(CanvasError::Colour), "{bad:?}");
        }
    }

    #[test]
    fn the_size_is_checked_before_anything_is_allocated() {
        for (w, h) in [(0, 0), (15, 100), (100, 15), (8193, 100), (100, 4321), (usize::MAX, usize::MAX)] {
            assert_eq!(Canvas::new(w, h, Rgb::BACKGROUND).unwrap_err(), CanvasError::Size { width: w, height: h });
        }
        let largest = Canvas::new(MAX_WIDTH, MAX_HEIGHT, Rgb::BACKGROUND);
        assert!(largest.is_ok());
        let small = Canvas::new(1280, 720, Rgb::BACKGROUND).unwrap();
        assert_eq!((small.coded_width(), small.coded_height()), (1280, 720));
        assert_eq!(small.luma().len(), 1280 * 720);
        assert_eq!(small.cb().len(), 640 * 360);
        let odd = Canvas::new(321, 181, Rgb::BACKGROUND).unwrap();
        assert_eq!((odd.coded_width(), odd.coded_height()), (336, 192));
    }

    #[test]
    fn text_wraps_at_words_and_the_scale_follows_the_picture() {
        let laid = layout("camera garden is not answering", 1280, 720);
        assert_eq!(laid.scale, 6);
        assert_eq!(laid.lines, ["camera garden is not", "answering"]);
        let small = layout("camera garden is not answering", 320, 180);
        assert_eq!(small.scale, 1);
        assert!(small.lines.len() <= MAX_LINES);
        assert_eq!(layout("", 640, 360).lines, [""]);
    }

    #[test]
    fn a_word_wider_than_the_picture_is_broken_and_four_lines_is_the_most() {
        let laid = layout(&"x".repeat(200), 320, 180);
        assert!(laid.lines.len() <= MAX_LINES);
        assert!(laid.lines.last().is_some_and(|l| l.ends_with("...")));
        let many = layout("a\nb\nc\nd\ne\nf", 1280, 720);
        assert_eq!(many.lines.len(), MAX_LINES);
    }

    #[test]
    fn text_is_drawn_centred_in_its_colour_and_only_there() {
        let mut canvas = Canvas::new(640, 360, Rgb::BACKGROUND).unwrap();
        let bg = canvas.background();
        canvas.draw_text("HI", Rgb::TEXT);
        let ink = Rgb::TEXT.to_yuv();
        let width = canvas.coded_width();
        let inked: Vec<(usize, usize)> = (0..360)
            .flat_map(|y| (0..640).map(move |x| (x, y)))
            .filter(|(x, y)| canvas.luma().get(y * width + x) == Some(&ink.y))
            .collect();
        assert!(inked.len() > 100);
        let (min_x, max_x) = (inked.iter().map(|p| p.0).min().unwrap(), inked.iter().map(|p| p.0).max().unwrap());
        let (min_y, max_y) = (inked.iter().map(|p| p.1).min().unwrap(), inked.iter().map(|p| p.1).max().unwrap());
        assert!(min_x > 640 / 4 && max_x < 640 * 3 / 4, "{min_x} {max_x}");
        assert!(min_y > 360 / 4 && max_y < 360 * 3 / 4, "{min_y} {max_y}");
        assert!((640 - 1 - max_x).abs_diff(min_x) <= 2 * layout("HI", 640, 360).scale);
        let outside = canvas.luma().iter().filter(|p| **p != bg.y && **p != ink.y).count();
        assert_eq!(outside, 0);
    }

    #[test]
    fn nothing_is_drawn_past_the_visible_picture() {
        let mut canvas = Canvas::new(17, 17, Rgb::BACKGROUND).unwrap();
        let laid = Layout { lines: vec!["WWWWWWWWWW".into(); 9], scale: 16 };
        canvas.draw_layout(&laid, Rgb::TEXT);
        let (cw, ch) = (canvas.coded_width(), canvas.coded_height());
        for y in 0..ch {
            for x in 0..cw {
                if x >= 17 || y >= 17 {
                    assert_eq!(canvas.luma().get(y * cw + x), Some(&canvas.background().y), "{x},{y}");
                }
            }
        }
    }
}
