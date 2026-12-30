//! The slate's two kinds of picture (ITU-T H.264, 7.3.3 and 7.3.4): an IDR
//! picture that draws a [`Canvas`], and a P picture that repeats the one
//! before it.
//!
//! # The IDR picture
//!
//! One slice, CAVLC, deblocking off, two kinds of macroblock.
//!
//! - A macroblock of four flat 8 x 8 luma squares and flat 4 x 4 chroma blocks
//!   (the background, and the text when it is drawn on the 8-pixel grid) is an
//!   Intra16x16 macroblock with DC prediction and DC levels only ([`super::dc`]):
//!   one byte for background beside background, a few for a piece of a letter.
//! - A macroblock with any other samples is `I_PCM`: its 384 samples verbatim.
//!
//! Both are lossless: every reconstructed sample equals the canvas, which is
//! what lets the next macroblock predict from the canvas itself.
//!
//! # The P picture
//!
//! A slice header and `mb_skip_run` = every macroblock: each is `P_Skip`, whose
//! motion vector predicts to zero with a zero neighbour (8.4.1.1), a copy of the
//! previous picture. A few bytes a picture, whatever the size.

use super::bitwriter::{BitWriter, nal_unit};
use super::dc::{self, DcLevels};
use super::params::{LOG2_MAX_FRAME_NUM, Params};
use crate::canvas::Canvas;

/// `nal_ref_idc` of the slate's pictures.
const REF_IDC: u8 = 2;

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

    /// Whether the `size` x `size` block at (`x`, `y`) is all `value`.
    #[cfg(test)]
    fn is_flat(&self, x: usize, y: usize, size: usize, value: u8) -> bool {
        (0..size).all(|row| {
            let samples = self.row(x, y + row, size);
            samples.len() == size && samples.iter().all(|&s| s == value)
        })
    }
}

/// Whether every sample of the macroblock at (`mx`, `my`) is the background (the slow rule that
/// `background_map` is held to).
#[cfg(test)]
fn is_background(canvas: &Canvas, mx: usize, my: usize) -> bool {
    let bg = canvas.background();
    let luma = Plane { data: canvas.luma(), stride: canvas.coded_width() };
    let cb = Plane { data: canvas.cb(), stride: canvas.coded_width() / 2 };
    let cr = Plane { data: canvas.cr(), stride: canvas.coded_width() / 2 };
    luma.is_flat(mx * 16, my * 16, 16, bg.y)
        && cb.is_flat(mx * 8, my * 8, 8, bg.u)
        && cr.is_flat(mx * 8, my * 8, 8, bg.v)
}

/// Which macroblocks are all background, raster order (`coded_width / 16` to a row): the rows of each
/// plane are checked whole, and only a row with ink in it is cut into macroblock widths.
fn background_map(canvas: &Canvas) -> Vec<bool> {
    let (mbw, mbh) = (canvas.coded_width() / 16, canvas.coded_height() / 16);
    let bg = canvas.background();
    let mut flat = vec![true; mbw * mbh];
    let planes = [
        (canvas.luma(), canvas.coded_width(), 16, bg.y),
        (canvas.cb(), canvas.coded_width() / 2, 8, bg.u),
        (canvas.cr(), canvas.coded_width() / 2, 8, bg.v),
    ];
    for (samples, stride, size, background) in planes {
        // A row of background to compare with: slice equality is a memcmp, a loop over the samples is not.
        let plain = vec![background; stride];
        let band = canvas.inked_macroblock_rows();
        let pairs = samples.chunks(stride).enumerate().skip(band.start * size).take((band.end - band.start) * size);
        for (y, row) in pairs {
            if row == plain.get(..row.len()).unwrap_or_default() {
                continue;
            }
            for (column, chunk) in row.chunks(size).enumerate() {
                if chunk != plain.get(..chunk.len()).unwrap_or_default()
                    && let Some(mark) = flat.get_mut(y / size * mbw + column)
                {
                    *mark = false;
                }
            }
        }
    }
    flat
}

/// The levels of macroblock (`mx`, `my`) as a predicted one, `None` for `I_PCM`, given which
/// macroblocks of the picture are all background (`flat`, raster order, `mbw` to a row). A background
/// macroblock whose left and top neighbours are background too predicts the background from both and
/// has no level (the first macroblock, which predicts 128, is the one exception), which spares the
/// sums of the general case: most of a picture.
fn classify_in(canvas: &Canvas, flat: &[bool], mbw: usize, mx: usize, my: usize) -> Option<DcLevels> {
    let at = my * mbw + mx;
    let plain = |other: usize| flat.get(other).copied().unwrap_or(false);
    let around = |none: bool, other: usize| none || plain(other);
    if (mx, my) != (0, 0) && plain(at) && around(mx == 0, at.wrapping_sub(1)) && around(my == 0, at.wrapping_sub(mbw)) {
        return Some(DcLevels::default());
    }
    dc::levels(canvas, mx, my)
}

/// Which macroblocks of a picture being written are `I_PCM`: what a predicted
/// macroblock's `coeff_token` table depends on (9.2.1). A skipped or predicted
/// neighbour has no AC coefficient.
pub(super) struct Neighbours {
    pcm: Vec<bool>,
    mbw: usize,
}

impl Neighbours {
    pub(super) fn new(mbw: usize, mbh: usize) -> Self {
        Self { pcm: vec![false; mbw * mbh], mbw }
    }

    fn beside_pcm(&self, mx: usize, my: usize) -> bool {
        let at = my * self.mbw + mx;
        let pcm = |other: usize| self.pcm.get(other).copied().unwrap_or(false);
        (mx > 0 && pcm(at - 1)) || (my > 0 && pcm(at - self.mbw))
    }

    /// Writes macroblock (`mx`, `my`) of `canvas`: predicted when `levels` has some, else `I_PCM`.
    /// `offset` is what the slice type adds to the `mb_type` of an intra macroblock.
    pub(super) fn write(
        &mut self,
        w: &mut BitWriter,
        canvas: &Canvas,
        offset: u32,
        (mx, my): (usize, usize),
        levels: Option<DcLevels>,
    ) -> bool {
        match levels {
            Some(levels) => dc::write(w, offset, self.beside_pcm(mx, my), &levels),
            None => {
                w.ue(offset + I_PCM);
                pcm_samples(w, canvas, mx, my);
                if let Some(mark) = self.pcm.get_mut(my * self.mbw + mx) {
                    *mark = true;
                }
                true
            }
        }
    }
}

/// `mb_type` of an `I_PCM` macroblock in an I slice (table 7-11).
const I_PCM: u32 = 25;

/// The alignment bits and the 384 samples of an `I_PCM` macroblock whose `mb_type` is written.
fn pcm_samples(w: &mut BitWriter, canvas: &Canvas, mx: usize, my: usize) {
    w.align_zero();
    let luma = Plane { data: canvas.luma(), stride: canvas.coded_width() };
    for row in 0..16 {
        w.bytes(luma.row(mx * 16, my * 16 + row, 16));
    }
    for samples in [canvas.cb(), canvas.cr()] {
        let plane = Plane { data: samples, stride: canvas.coded_width() / 2 };
        for row in 0..8 {
            w.bytes(plane.row(mx * 8, my * 8 + row, 8));
        }
    }
}

/// The IDR picture of `canvas` as a NAL unit (type 5), or `None` when it
/// would come to more than `limit` bytes (the caller draws smaller text).
/// `canvas` must be the size `params` says.
pub fn encode_idr(params: &Params, canvas: &Canvas, idr_pic_id: u32, limit: usize) -> Option<Vec<u8>> {
    let (mbw, mbh) = (usize::try_from(params.width_mbs).ok()?, usize::try_from(params.height_mbs).ok()?);
    if canvas.coded_width() != mbw * 16 || canvas.coded_height() != mbh * 16 {
        return None;
    }
    let mut w = BitWriter::with_capacity(mbw * mbh + 4096);
    w.ue(0); // first_mb_in_slice
    w.ue(7); // slice_type: I, every slice of the picture
    w.ue(u32::from(params.pps_id));
    w.bits(0, LOG2_MAX_FRAME_NUM); // frame_num
    w.ue(idr_pic_id);
    w.bit(false); // no_output_of_prior_pics_flag
    w.bit(false); // long_term_reference_flag
    w.se(0); // slice_qp_delta
    w.ue(1); // disable_deblocking_filter_idc
    let mut around = Neighbours::new(mbw, mbh);
    let flat = background_map(canvas);
    for my in 0..mbh {
        for mx in 0..mbw {
            let levels = classify_in(canvas, &flat, mbw, mx, my);
            if !around.write(&mut w, canvas, 0, (mx, my), levels) {
                return None;
            }
        }
        if w.bit_len() / 8 > limit {
            return None;
        }
    }
    let rbsp = w.finish();
    (rbsp.len() <= limit).then(|| nal_unit(REF_IDC, 5, &rbsp))
}

/// A P picture of `params.macroblocks()` skipped macroblocks, `frame_num`
/// pictures after the IDR (modulo 256), as a NAL unit (type 1).
pub fn encode_skip(params: &Params, frame_num: u32) -> Vec<u8> {
    let mut w = BitWriter::with_capacity(16);
    w.ue(0); // first_mb_in_slice
    w.ue(0); // slice_type: P
    w.ue(u32::from(params.pps_id));
    w.bits(frame_num, LOG2_MAX_FRAME_NUM);
    w.bit(false); // num_ref_idx_active_override_flag
    w.bit(false); // ref_pic_list_modification_flag_l0
    w.bit(false); // adaptive_ref_pic_marking_mode_flag
    w.se(0); // slice_qp_delta
    w.ue(1); // disable_deblocking_filter_idc
    w.ue(u32::try_from(params.macroblocks()).unwrap_or(u32::MAX)); // mb_skip_run
    nal_unit(REF_IDC, 1, &w.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Rgb;

    /// How many macroblocks of each kind a canvas has: `I_PCM`, predicted with no
    /// level, predicted with levels.
    fn census(canvas: &Canvas) -> (usize, usize, usize) {
        let (mut pcm, mut plain, mut levelled) = (0, 0, 0);
        for my in 0..canvas.coded_height() / 16 {
            for mx in 0..canvas.coded_width() / 16 {
                match dc::levels(canvas, mx, my) {
                    None => pcm += 1,
                    Some(levels) if levels == DcLevels::default() => plain += 1,
                    Some(_) => levelled += 1,
                }
            }
        }
        (pcm, plain, levelled)
    }

    #[test]
    fn a_plain_background_is_one_correction_and_the_rest_costs_nothing() {
        for background in [Rgb(0x20, 0x20, 0x20), Rgb(0, 0, 0), Rgb(0xFF, 0xFF, 0xFF), Rgb(0x10, 0x30, 0xA0)] {
            let canvas = Canvas::new(320, 240, background).unwrap();
            let (pcm, plain, levelled) = census(&canvas);
            assert_eq!((pcm, plain + levelled), (0, 300));
            assert_eq!(levelled, 1, "only the first macroblock predicts 128: {background:?}");
        }
    }

    #[test]
    fn the_shortcut_classifies_every_macroblock_as_the_general_rule_does() {
        for (w, h, bg) in [(640, 360, Rgb(0x10, 0x30, 0xA0)), (320, 240, Rgb(0, 0, 0)), (48, 48, Rgb(0xFF, 0xFF, 0xFF))]
        {
            let mut canvas = Canvas::new(w, h, bg).unwrap();
            canvas.fill_rect(10, 3, 118, 40, Rgb(0xE0, 0x80, 0x10));
            canvas.draw_text("CAMERA OFFLINE\n3 min 05 s", Rgb(0xF0, 0xF0, 0xF0));
            let (mbw, mbh) = (canvas.coded_width() / 16, canvas.coded_height() / 16);
            let flat = background_map(&canvas);
            let slow: Vec<bool> = (0..mbw * mbh).map(|at| is_background(&canvas, at % mbw, at / mbw)).collect();
            assert_eq!(flat, slow, "{w}x{h}: the row-wise map");
            for my in 0..mbh {
                for mx in 0..mbw {
                    let (a, b) = (dc::levels(&canvas, mx, my), classify_in(&canvas, &flat, mbw, mx, my));
                    assert_eq!(a, b, "{w}x{h} macroblock ({mx}, {my})");
                }
            }
        }
    }

    #[test]
    fn text_on_the_grid_needs_no_pcm_and_small_text_does() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let mut canvas = Canvas::new(w, h, Rgb(0x20, 0x20, 0x20)).unwrap();
            canvas.draw_text("STREAM IS OFFLINE\n3 min 05 s", Rgb(0xE0, 0xE0, 0xE0));
            let (pcm, _, levelled) = census(&canvas);
            assert_eq!(pcm, 0, "{w}x{h}");
            assert!(levelled > 20, "{w}x{h}: {levelled}");
        }
        let mut canvas = Canvas::new(320, 240, Rgb(0x10, 0x30, 0xA0)).unwrap();
        canvas.draw_text("CAMERA OFFLINE", Rgb(0xF0, 0xF0, 0xF0));
        let (pcm, _, _) = census(&canvas);
        assert!(pcm > 10, "text too small for the grid is carried verbatim: {pcm}");
    }

    #[test]
    fn a_skip_picture_is_a_few_bytes_whatever_the_size() {
        for (w, h) in [(16, 16), (1920, 1080), (7680, 4320)] {
            let params = Params::after_camera(None, (w, h));
            assert!(encode_skip(&params, 7).len() <= 16, "{w}x{h}");
        }
    }

    #[test]
    fn a_picture_over_the_limit_is_refused_not_cut() {
        let params = Params::after_camera(None, (320, 240));
        let mut canvas = Canvas::new(320, 240, Rgb(0, 0, 0)).unwrap();
        canvas.fill_rect(0, 0, 320, 240, Rgb(255, 255, 255));
        canvas.fill_rect(1, 1, 318, 238, Rgb(0, 0, 0));
        assert!(encode_idr(&params, &canvas, 0, 1000).is_none());
        assert!(encode_idr(&params, &canvas, 0, 1 << 20).is_some());
    }

    #[test]
    fn a_canvas_of_another_size_is_refused() {
        let params = Params::after_camera(None, (320, 240));
        let canvas = Canvas::new(320, 256, Rgb(0, 0, 0)).unwrap();
        assert!(encode_idr(&params, &canvas, 0, usize::MAX).is_none());
    }
}
