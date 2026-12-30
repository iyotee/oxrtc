//! The predicted macroblock of a slate: Intra16x16 with DC prediction and DC
//! levels only, which reconstructs a macroblock of flat quadrants **exactly**.
//!
//! The slate's text is drawn on an 8-pixel grid when the picture is large
//! enough (`layout.rs`), so a macroblock of it is four flat 8 x 8 luma squares
//! and flat 4 x 4 chroma blocks. Such a macroblock costs a few bytes here
//! against the 385 of `I_PCM`. So does the background, which is the same case.
//!
//! # Why the samples are exact
//!
//! The residual of the macroblock (its samples less the DC prediction, the
//! luma's one value, each chroma block's own) is one value per 4 x 4 block, so
//! only DC coefficients are needed. With `r` the 4 x 4 matrix of the luma
//! residuals and `H` the transform of 8.5.10, the levels `c = H r H / 4` are
//! integers for flat quadrants, the decoder's `f = H c H` is `4 r`, and at
//! `qP` 16 the DC scaling of 8.5.10 is `(256 f + 8) >> 4 = 16 f = 64 r`, which
//! the inverse transform `(x + 32) >> 6` turns into `r`. For chroma the levels
//! `H r H` of 8.5.11 give `f = 4 r`, and at `QP'c` 10 (the luma's 16 and a
//! `chroma_qp_index_offset` of -6) the scaling `((256 f) << 1) >> 5 = 16 f` is
//! again `64 r`.

use super::bitwriter::BitWriter;
use super::cavlc::{self, Table};
use crate::canvas::Canvas;

/// A plane of samples, read without ever indexing out of it.
struct Plane<'a> {
    data: &'a [u8],
    stride: usize,
}

impl Plane<'_> {
    /// `len` samples of row `y` from `x`.
    fn row(&self, x: usize, y: usize, len: usize) -> &[u8] {
        let start = y * self.stride + x;
        self.data.get(start..start + len).unwrap_or_default()
    }

    /// The value of the `size` x `size` square at (`x`, `y`), if it has one.
    fn flat(&self, x: usize, y: usize, size: usize) -> Option<u8> {
        let value = *self.row(x, y, 1).first()?;
        (0..size)
            .all(|line| {
                let samples = self.row(x, y + line, size);
                samples.len() == size && samples.iter().all(|&s| s == value)
            })
            .then_some(value)
    }

    /// The sum of `len` samples going right from (`x`, `y`).
    fn sum_row(&self, x: usize, y: usize, len: usize) -> u32 {
        self.row(x, y, len).iter().map(|&s| u32::from(s)).sum()
    }

    /// The sum of `len` samples going down from (`x`, `y`).
    fn sum_column(&self, x: usize, y: usize, len: usize) -> u32 {
        (0..len).map(|i| self.row(x, y + i, 1).first().map_or(0, |&s| u32::from(s))).sum()
    }
}

fn planes(canvas: &Canvas) -> [Plane<'_>; 3] {
    let width = canvas.coded_width();
    [
        Plane { data: canvas.luma(), stride: width },
        Plane { data: canvas.cb(), stride: width / 2 },
        Plane { data: canvas.cr(), stride: width / 2 },
    ]
}

/// Intra16x16 DC prediction of the luma macroblock at (`mx`, `my`), 8.3.3.3.
fn luma_dc(plane: &Plane<'_>, mx: usize, my: usize) -> u32 {
    let (x, y) = (mx * 16, my * 16);
    match (mx > 0, my > 0) {
        (true, true) => (plane.sum_column(x - 1, y, 16) + plane.sum_row(x, y - 1, 16) + 16) >> 5,
        (true, false) => (plane.sum_column(x - 1, y, 16) + 8) >> 4,
        (false, true) => (plane.sum_row(x, y - 1, 16) + 8) >> 4,
        (false, false) => 128,
    }
}

/// Chroma DC prediction of the four 4 x 4 blocks of the 8 x 8 macroblock at
/// (`mx`, `my`), in the order (0,0) (4,0) (0,4) (4,4), 8.3.4.1 to 8.3.4.3.
fn chroma_dc(plane: &Plane<'_>, mx: usize, my: usize) -> [u32; 4] {
    let (x, y) = (mx * 8, my * 8);
    let (left, top) = (mx > 0, my > 0);
    let l = |half: usize| plane.sum_column(x.wrapping_sub(1), y + half * 4, 4);
    let t = |half: usize| plane.sum_row(x + half * 4, y.wrapping_sub(1), 4);
    let both_or_one = |half_x: usize, half_y: usize| match (left, top) {
        (true, true) => (l(half_y) + t(half_x) + 4) >> 3,
        (true, false) => (l(half_y) + 2) >> 2,
        (false, true) => (t(half_x) + 2) >> 2,
        (false, false) => 128,
    };
    let top_first = |half_x: usize| match (top, left) {
        (true, _) => (t(half_x) + 2) >> 2,
        (false, true) => (l(0) + 2) >> 2,
        (false, false) => 128,
    };
    let left_first = |half_y: usize| match (left, top) {
        (true, _) => (l(half_y) + 2) >> 2,
        (false, true) => (t(0) + 2) >> 2,
        (false, false) => 128,
    };
    [both_or_one(0, 0), top_first(1), left_first(1), both_or_one(1, 1)]
}

/// The DC levels of one predicted macroblock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DcLevels {
    /// The Intra16x16 DC block in scan order: only the first five positions can be used.
    pub luma: [i32; 16],
    /// The Cb DC block.
    pub cb: [i32; 4],
    /// The Cr DC block.
    pub cr: [i32; 4],
}

/// The 2 x 2 transform of the residuals of four flat blocks (raster order):
/// with the scaling of the module's header, both the chroma levels and the luma
/// levels at the lowest horizontal and vertical frequencies.
fn hadamard([a, b, c, d]: [i32; 4]) -> [i32; 4] {
    [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d]
}

/// The four squares of side `size` of the macroblock-sized square at (`x`, `y`), raster order, when
/// each is flat.
fn quadrants(plane: &Plane<'_>, x: usize, y: usize, size: usize) -> Option<[u8; 4]> {
    Some([
        plane.flat(x, y, size)?,
        plane.flat(x + size, y, size)?,
        plane.flat(x, y + size, size)?,
        plane.flat(x + size, y + size, size)?,
    ])
}

/// The levels that make the macroblock at (`mx`, `my`) from its DC prediction
/// on the neighbours' samples in `canvas`, or `None` when it is not one of
/// flat quadrants and has to be `I_PCM`.
pub fn levels(canvas: &Canvas, mx: usize, my: usize) -> Option<DcLevels> {
    let [luma, cb, cr] = planes(canvas);
    let residuals = |values: [u8; 4], preds: [u32; 4]| {
        let mut out = [0i32; 4];
        for ((slot, value), pred) in out.iter_mut().zip(values).zip(preds) {
            *slot = i32::from(value) - i32::try_from(pred).unwrap_or(128);
        }
        out
    };
    let squares = quadrants(&luma, mx * 16, my * 16, 8)?;
    let prediction = luma_dc(&luma, mx, my);
    let [c0, horizontal, vertical, diagonal] = hadamard(residuals(squares, [prediction; 4]));
    let mut out = DcLevels::default();
    // The zigzag of 8.4.2: (0,0), (1,0), (0,1), (0,2), (1,1) as (horizontal, vertical).
    (out.luma[0], out.luma[1], out.luma[2], out.luma[4]) = (c0, horizontal, vertical, diagonal);
    for (levels, plane) in [(&mut out.cb, &cb), (&mut out.cr, &cr)] {
        let blocks = quadrants(plane, mx * 8, my * 8, 4)?;
        *levels = hadamard(residuals(blocks, chroma_dc(plane, mx, my)));
    }
    Some(out)
}

/// `mb_type` (`I_16x16_2_0_0`, `00100`), `intra_chroma_pred_mode` (`1`), `mb_qp_delta` (`1`) and an
/// empty luma DC block with `nC` 0 (`1`): a macroblock that is the background beside the background
/// is these eight bits, so a plain row of them is a row of one byte each.
pub const PLAIN_MACROBLOCK: u32 = 0b0010_0111;

/// The `mb_type` of an Intra16x16 macroblock, DC prediction, no AC, in an I
/// slice; `chroma`: with its chroma DC blocks (table 7-11).
fn mb_type(chroma: bool) -> u32 {
    if chroma { 7 } else { 3 }
}

/// Writes the macroblock of `levels`. `offset` is what a P slice adds to the
/// `mb_type` of an intra macroblock (5, table 7-13); `beside_pcm`: the left or
/// the upper macroblock is `I_PCM`. `false` when a block is outside what
/// [`cavlc::write_block`] writes, which the levels of 8-bit samples never are.
#[must_use]
pub fn write(w: &mut BitWriter, offset: u32, beside_pcm: bool, levels: &DcLevels) -> bool {
    if offset == 0 && !beside_pcm && *levels == DcLevels::default() {
        w.bits(PLAIN_MACROBLOCK, 8);
        return true;
    }
    let chroma = levels.cb != [0; 4] || levels.cr != [0; 4];
    w.ue(offset + mb_type(chroma));
    w.ue(0); // intra_chroma_pred_mode: DC
    w.se(0); // mb_qp_delta
    let table = if beside_pcm { Table::LumaBesidePcm } else { Table::Luma };
    let mut written = cavlc::write_block(w, table, &levels.luma);
    if chroma {
        written &= cavlc::write_block(w, Table::ChromaDc, &levels.cb);
        written &= cavlc::write_block(w, Table::ChromaDc, &levels.cr);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Rgb;

    #[test]
    fn the_plain_macroblock_byte_is_what_the_syntax_writes() {
        let mut long = BitWriter::new();
        long.ue(mb_type(false));
        long.ue(0);
        long.se(0);
        assert!(cavlc::write_block(&mut long, Table::Luma, &[0; 16]));
        let mut short = BitWriter::new();
        assert!(write(&mut short, 0, false, &DcLevels::default()));
        assert_eq!(long.finish(), short.finish());
    }

    #[test]
    fn flat_quadrants_have_levels_and_anything_else_has_none() {
        let mut canvas = Canvas::new(48, 48, Rgb(0x20, 0x20, 0x20)).unwrap();
        canvas.fill_rect(16, 16, 8, 8, Rgb(0xE0, 0xE0, 0xE0));
        let one = levels(&canvas, 1, 1).unwrap();
        assert!(one.luma[0] != 0 && one.luma[1] != 0 && one.luma[2] != 0 && one.luma[4] != 0, "{one:?}");
        assert_eq!((one.cb, one.cr), ([0; 4], [0; 4]), "grey ink has no chroma residual");
        canvas.fill_rect(32, 32, 3, 3, Rgb(0xE0, 0xE0, 0xE0));
        assert!(levels(&canvas, 2, 2).is_none(), "ink off the 8-pixel grid");
    }

    #[test]
    fn coloured_ink_on_the_grid_has_chroma_levels() {
        let mut canvas = Canvas::new(48, 48, Rgb(0x10, 0x30, 0xA0)).unwrap();
        canvas.fill_rect(24, 16, 8, 8, Rgb(0xE0, 0x80, 0x10));
        let found = levels(&canvas, 1, 1).unwrap();
        assert!(found.cb != [0; 4] && found.cr != [0; 4], "{found:?}");
    }
}
