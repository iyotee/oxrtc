//! The slate's two kinds of picture (ITU-T H.264, 7.3.3 and 7.3.4): an IDR
//! picture that draws a [`Canvas`], and a P picture that repeats the one
//! before it.
//!
//! # The IDR picture
//!
//! One slice, CAVLC, deblocking off, Intra16x16 or `I_PCM` macroblocks only.
//!
//! - A macroblock that is all background is an Intra16x16 macroblock with DC
//!   prediction for luma and chroma and no AC residual. DC prediction takes the
//!   mean of the neighbours' edge samples, which is the background wherever the
//!   neighbour is background; where a text macroblock stands on the left or
//!   above, the prediction is something else and one DC level corrects it. At
//!   QP 28 (luma) and QP'c 22 (chroma, `chroma_qp_index_offset` -6) a DC level
//!   of `n` adds exactly `n` to every sample: the luma DC of 8.5.10 is
//!   `(64 n + 32) >> 6`-exact because `LevelScale(4, 0, 0) = 256` and the
//!   `>> 2` of qP < 36 leave `64 n`; the chroma DC of 8.5.11 gives `64 n` for
//!   the same reason at QP'c 22. The first macroblock has no neighbours (the
//!   prediction is 128), so the same correction paints a dark background.
//! - A macroblock with any other sample is `I_PCM`: its 384 samples verbatim,
//!   so the text is lossless. A flat macroblock whose four chroma 4 x 4 blocks
//!   would not predict one value (a text neighbour touching only part of its
//!   edge) is `I_PCM` too: one level cannot correct four values.
//!
//! Every reconstructed sample equals the canvas, which is what lets the next
//! macroblock predict from the canvas itself.
//!
//! # The P picture
//!
//! A slice header and `mb_skip_run` = every macroblock: each is `P_Skip`, whose
//! motion vector predicts to zero with a zero neighbour (8.4.1.1), a copy of the
//! previous picture. A few bytes a picture, whatever the size.

use super::bitwriter::{BitWriter, nal_unit};
use super::cavlc::{self, Table};
use super::params::{LOG2_MAX_FRAME_NUM, Params};
use crate::canvas::Canvas;

/// `nal_ref_idc` of the slate's pictures.
const REF_IDC: u8 = 2;

/// `total_coeff` an `I_PCM` macroblock counts as for its neighbours (9.2.1).
const PCM_COEFFS: u32 = 16;

/// What one macroblock of an IDR picture is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pcm,
    Flat,
}

/// A plane of samples, read without ever indexing out of it.
struct Plane<'a> {
    data: &'a [u8],
    stride: usize,
}

impl Plane<'_> {
    fn at(&self, x: usize, y: usize) -> u32 {
        self.data.get(y * self.stride + x).map_or(0, |v| u32::from(*v))
    }

    /// `len` samples of row `y` from `x`.
    fn row(&self, x: usize, y: usize, len: usize) -> &[u8] {
        let start = y * self.stride + x;
        self.data.get(start..start + len).unwrap_or_default()
    }

    /// Whether the `size` x `size` block at (`x`, `y`) is all `value`.
    fn is_flat(&self, x: usize, y: usize, size: usize, value: u8) -> bool {
        (0..size).all(|row| {
            let samples = self.row(x, y + row, size);
            samples.len() == size && samples.iter().all(|&s| s == value)
        })
    }

    /// The sum of `len` samples going right from (`x`, `y`).
    fn sum_row(&self, x: usize, y: usize, len: usize) -> u32 {
        self.row(x, y, len).iter().map(|&s| u32::from(s)).sum()
    }

    /// The sum of `len` samples going down from (`x`, `y`).
    fn sum_column(&self, x: usize, y: usize, len: usize) -> u32 {
        (0..len).map(|i| self.at(x, y + i)).sum()
    }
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

/// The correction a flat macroblock needs: DC level deltas for luma, Cb and Cr
/// (`None`: the chroma blocks predict unequal values, so it must be `I_PCM`).
fn corrections(canvas: &Canvas, mx: usize, my: usize) -> Option<(i32, i32, i32)> {
    let bg = canvas.background();
    let luma = Plane { data: canvas.luma(), stride: canvas.coded_width() };
    let (cb, cr) = (
        Plane { data: canvas.cb(), stride: canvas.coded_width() / 2 },
        Plane { data: canvas.cr(), stride: canvas.coded_width() / 2 },
    );
    let one = |plane: &Plane<'_>, background: u8| {
        let preds = chroma_dc(plane, mx, my);
        let first = preds.first().copied()?;
        preds.iter().all(|&p| p == first).then(|| i32::from(background) - i32::try_from(first).unwrap_or(128))
    };
    let delta_luma = i32::from(bg.y) - i32::try_from(luma_dc(&luma, mx, my)).unwrap_or(128);
    Some((delta_luma, one(&cb, bg.u)?, one(&cr, bg.v)?))
}

fn classify(canvas: &Canvas, mx: usize, my: usize) -> (Kind, (i32, i32, i32)) {
    let bg = canvas.background();
    let luma = Plane { data: canvas.luma(), stride: canvas.coded_width() };
    let cb = Plane { data: canvas.cb(), stride: canvas.coded_width() / 2 };
    let cr = Plane { data: canvas.cr(), stride: canvas.coded_width() / 2 };
    let flat = luma.is_flat(mx * 16, my * 16, 16, bg.y)
        && cb.is_flat(mx * 8, my * 8, 8, bg.u)
        && cr.is_flat(mx * 8, my * 8, 8, bg.v);
    match flat.then(|| corrections(canvas, mx, my)).flatten() {
        Some(deltas) => (Kind::Flat, deltas),
        None => (Kind::Pcm, (0, 0, 0)),
    }
}

fn pcm_macroblock(w: &mut BitWriter, canvas: &Canvas, mx: usize, my: usize) {
    w.ue(25); // I_PCM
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

fn flat_macroblock(w: &mut BitWriter, nc: u32, (luma, cb, cr): (i32, i32, i32)) {
    let chroma = u32::from(cb != 0 || cr != 0);
    w.ue(3 + 4 * chroma); // I_16x16_2_<chroma>_0: DC prediction
    w.ue(0); // intra_chroma_pred_mode: DC
    w.se(0); // mb_qp_delta
    cavlc::write_dc_block(w, Table::Luma(nc), luma);
    if chroma == 1 {
        cavlc::write_dc_block(w, Table::ChromaDc, cb);
        cavlc::write_dc_block(w, Table::ChromaDc, cr);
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
    let mut coefficients = vec![0u32; mbw * mbh];
    for my in 0..mbh {
        for mx in 0..mbw {
            let (kind, deltas) = classify(canvas, mx, my);
            let at = my * mbw + mx;
            match kind {
                Kind::Pcm => {
                    pcm_macroblock(&mut w, canvas, mx, my);
                    *coefficients.get_mut(at)? = PCM_COEFFS;
                }
                Kind::Flat => {
                    let left = (mx > 0).then(|| coefficients.get(at - 1).copied()).flatten();
                    let top = (my > 0).then(|| coefficients.get(at - mbw).copied()).flatten();
                    flat_macroblock(&mut w, cavlc::nc(left, top), deltas);
                }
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

    /// How many macroblocks of each kind a canvas has: `I_PCM`, flat with no
    /// correction, flat with a correction.
    fn census(canvas: &Canvas) -> (usize, usize, usize) {
        let (mut pcm, mut plain, mut corrected) = (0, 0, 0);
        for my in 0..canvas.coded_height() / 16 {
            for mx in 0..canvas.coded_width() / 16 {
                match classify(canvas, mx, my) {
                    (Kind::Pcm, _) => pcm += 1,
                    (Kind::Flat, (0, 0, 0)) => plain += 1,
                    (Kind::Flat, _) => corrected += 1,
                }
            }
        }
        (pcm, plain, corrected)
    }

    #[test]
    fn a_plain_background_is_one_correction_and_the_rest_costs_nothing() {
        for background in [Rgb(0x20, 0x20, 0x20), Rgb(0, 0, 0), Rgb(0xFF, 0xFF, 0xFF), Rgb(0x10, 0x30, 0xA0)] {
            let canvas = Canvas::new(320, 240, background).unwrap();
            let (pcm, plain, corrected) = census(&canvas);
            assert_eq!((pcm, plain + corrected), (0, 300));
            assert_eq!(corrected, 1, "only the first macroblock predicts 128: {background:?}");
        }
    }

    #[test]
    fn text_makes_pcm_macroblocks() {
        let mut canvas = Canvas::new(640, 360, Rgb(0x10, 0x30, 0xA0)).unwrap();
        canvas.draw_text("CAMERA OFFLINE", Rgb(0xF0, 0xF0, 0xF0));
        let (pcm, plain, corrected) = census(&canvas);
        assert!(pcm > 20 && pcm < 200, "{pcm}");
        assert_eq!(pcm + plain + corrected, 40 * 23);
    }

    #[test]
    fn a_flat_macroblock_beside_ink_is_corrected_or_falls_back_to_pcm() {
        // A rectangle whose right edge is the macroblock boundary at x = 128.
        let mut canvas = Canvas::new(320, 240, Rgb(0x20, 0x20, 0x20)).unwrap();
        canvas.fill_rect(10, 0, 118, 40, Rgb(0xE0, 0x80, 0x10));
        // Row 0: its left neighbour is ink all down the edge and nothing is above, so every chroma block
        // predicts the same value and one DC level corrects the macroblock.
        assert!(matches!(classify(&canvas, 8, 0), (Kind::Flat, d) if d != (0, 0, 0)));
        // Row 1: ink on the left, background above: the chroma blocks predict unequal values.
        assert!(matches!(classify(&canvas, 8, 1), (Kind::Pcm, _)));
        // Far from the ink nothing is corrected.
        assert!(matches!(classify(&canvas, 12, 5), (Kind::Flat, (0, 0, 0))));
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
