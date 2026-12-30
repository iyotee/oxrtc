//! The P picture that changes the text (ITU-T H.264, 7.3.4 and 7.3.5): the
//! macroblocks whose samples differ from the picture before are intra
//! macroblocks of the new canvas, every other one is skipped.
//!
//! A slice of P macroblocks is a run of `mb_skip_run` (skipped macroblocks)
//! followed by one coded macroblock, repeated; when the last macroblock of the
//! picture is coded no run follows it. A coded macroblock is the IDR picture's
//! (predicted with DC levels, or `I_PCM`), its `mb_type` raised by 5 (table
//! 7-13); intra prediction reads the neighbours' samples whether they were
//! coded or skipped (`constrained_intra_pred_flag` 0), and both are the new
//! canvas's. Either kind is lossless, so the picture the decoder holds is the
//! new canvas exactly, and deblocking is off, so a skipped macroblock next to a
//! coded one keeps its samples. Skipped macroblocks predict a zero motion
//! vector whatever their neighbours are: an intra neighbour counts as a zero
//! vector with no reference (8.4.1.1 and 8.4.1.3), so the median of zeros is
//! zero.
//!
//! A clock that changes one digit a second costs a few tens of bytes; a whole
//! new line costs the line's macroblocks. The caller compares the result with
//! an IDR picture and sends the smaller.

use super::bitwriter::{BitWriter, nal_unit};
use super::dc;
use super::params::{LOG2_MAX_FRAME_NUM, Params};
use super::picture::Neighbours;
use crate::canvas::Canvas;

/// `nal_ref_idc` of the slate's pictures.
const REF_IDC: u8 = 2;

/// What a P slice adds to the `mb_type` of an intra macroblock (table 7-13).
const INTRA_IN_P: u32 = 5;

/// The macroblocks of `new` that differ from `old`, in raster order, as
/// (column, row). Canvases of different sizes have none to compare: every
/// macroblock of `new` is listed.
///
/// Rows are compared whole first (one comparison of a row of the picture
/// that did not change), and only a row that differs is cut into macroblock
/// widths: about a fifth of the work of asking each macroblock in turn.
pub fn changed(old: &Canvas, new: &Canvas) -> Vec<(usize, usize)> {
    let (mbw, mbh) = (new.coded_width() / 16, new.coded_height() / 16);
    if old.coded_width() != new.coded_width() || old.coded_height() != new.coded_height() {
        return (0..mbw * mbh).map(|at| (at % mbw, at / mbw)).collect();
    }
    let mut marked = vec![false; mbw * mbh];
    // Outside the bands the two canvases were painted on, both are the background.
    let (a, b) = (old.inked_macroblock_rows(), new.inked_macroblock_rows());
    let rows = match (a.is_empty(), b.is_empty()) {
        (true, true) => 0..0,
        (true, false) => b,
        (false, true) => a,
        (false, false) => a.start.min(b.start)..a.end.max(b.end),
    };
    let planes = [
        (old.luma(), new.luma(), new.coded_width(), 16),
        (old.cb(), new.cb(), new.coded_width() / 2, 8),
        (old.cr(), new.cr(), new.coded_width() / 2, 8),
    ];
    for (before, after, stride, size) in planes {
        let first = rows.start * size;
        let band = (rows.end - rows.start) * size;
        let pairs = before.chunks(stride).zip(after.chunks(stride)).enumerate().skip(first).take(band);
        for (y, (a, b)) in pairs {
            if a == b {
                continue;
            }
            for (column, (ca, cb)) in a.chunks(size).zip(b.chunks(size)).enumerate() {
                if ca != cb
                    && let Some(mark) = marked.get_mut(y / size * mbw + column)
                {
                    *mark = true;
                }
            }
        }
    }
    marked.iter().enumerate().filter(|(_, m)| **m).map(|(at, _)| (at % mbw, at / mbw)).collect()
}

/// The P picture that turns the decoder's picture `old` into `new`,
/// `frame_num` pictures after the IDR (modulo 256), as a NAL unit (type 1); a
/// picture with no change is the skipped picture. `None` when it would come
/// to more than `limit` bytes (the caller sends an IDR picture) or when the
/// canvases are not the size `params` says.
pub fn encode_update(params: &Params, old: &Canvas, new: &Canvas, frame_num: u32, limit: usize) -> Option<Vec<u8>> {
    let (mbw, mbh) = (usize::try_from(params.width_mbs).ok()?, usize::try_from(params.height_mbs).ok()?);
    let size_ok = |c: &Canvas| c.coded_width() == mbw * 16 && c.coded_height() == mbh * 16;
    if !size_ok(old) || !size_ok(new) {
        return None;
    }
    let list = changed(old, new);
    let mut w = BitWriter::with_capacity(limit.min(list.len() * 64) + 32);
    w.ue(0); // first_mb_in_slice
    w.ue(0); // slice_type: P
    w.ue(u32::from(params.pps_id));
    w.bits(frame_num, LOG2_MAX_FRAME_NUM);
    w.bit(false); // num_ref_idx_active_override_flag
    w.bit(false); // ref_pic_list_modification_flag_l0
    w.bit(false); // adaptive_ref_pic_marking_mode_flag
    w.se(0); // slice_qp_delta
    w.ue(1); // disable_deblocking_filter_idc
    let mut around = Neighbours::new(mbw, mbh);
    let mut next = 0usize;
    for (mx, my) in &list {
        let at = my * mbw + mx;
        w.ue(u32::try_from(at - next).ok()?); // mb_skip_run
        if !around.write(&mut w, new, INTRA_IN_P, (*mx, *my), dc::levels(new, *mx, *my)) || w.bit_len() / 8 > limit {
            return None;
        }
        next = at + 1;
    }
    if next < mbw * mbh {
        w.ue(u32::try_from(mbw * mbh - next).ok()?); // the trailing skipped macroblocks
    }
    let rbsp = w.finish();
    (rbsp.len() <= limit).then(|| nal_unit(REF_IDC, 1, &rbsp))
}

#[cfg(test)]
mod tests {
    use super::super::picture::encode_skip;
    use super::*;
    use crate::canvas::Rgb;

    fn drawn(text: &str) -> Canvas {
        let mut canvas = Canvas::new(640, 360, Rgb(0x20, 0x20, 0x20)).unwrap();
        canvas.draw_text(text, Rgb(0xE0, 0xE0, 0xE0));
        canvas
    }

    #[test]
    fn no_change_is_the_skipped_picture() {
        let params = Params::after_camera(None, (640, 360));
        let canvas = drawn("STREAM IS OFFLINE\n3 min 05 s");
        let same = encode_update(&params, &canvas, &canvas, 5, 1 << 20).unwrap();
        assert_eq!(same, encode_skip(&params, 5));
    }

    #[test]
    fn a_changed_digit_costs_a_few_macroblocks_not_the_picture() {
        let params = Params::after_camera(None, (640, 360));
        let (old, new) = (drawn("OFFLINE\n3 min 05 s"), drawn("OFFLINE\n3 min 06 s"));
        let list = changed(&old, &new);
        assert!(!list.is_empty() && list.len() <= 6, "{} macroblocks", list.len());
        let update = encode_update(&params, &old, &new, 1, 1 << 20).unwrap();
        assert!(update.len() < 385 * list.len() + 64, "{} bytes", update.len());
        assert!(update.len() > 385 * list.len(), "text off the 8-pixel grid is in the picture verbatim");
    }

    #[test]
    fn a_changed_digit_on_the_grid_costs_tens_of_bytes() {
        let params = Params::after_camera(None, (1920, 1080));
        let drawn = |text: &str| {
            let mut canvas = Canvas::new(1920, 1080, Rgb(0x20, 0x20, 0x20)).unwrap();
            canvas.draw_text(text, Rgb(0xE0, 0xE0, 0xE0));
            canvas
        };
        let (old, new) = (drawn("OFFLINE\n3 min 05 s"), drawn("OFFLINE\n3 min 06 s"));
        let update = encode_update(&params, &old, &new, 1, 1 << 20).unwrap();
        assert!(update.len() < 400, "{} bytes", update.len());
    }

    #[test]
    fn the_limit_refuses_instead_of_cutting() {
        let params = Params::after_camera(None, (640, 360));
        let (old, new) = (drawn("OFFLINE"), drawn("A DIFFERENT TEXT ALTOGETHER"));
        assert!(encode_update(&params, &old, &new, 1, 100).is_none());
        assert!(encode_update(&params, &old, &new, 1, 1 << 20).is_some());
    }

    #[test]
    fn a_canvas_of_another_size_is_refused() {
        let params = Params::after_camera(None, (640, 360));
        let other = Canvas::new(320, 240, Rgb(0, 0, 0)).unwrap();
        assert!(encode_update(&params, &other, &drawn("X"), 1, usize::MAX).is_none());
    }

    #[test]
    fn a_changed_last_macroblock_has_no_trailing_run() {
        let params = Params::after_camera(None, (64, 64));
        let old = Canvas::new(64, 64, Rgb(0x20, 0x20, 0x20)).unwrap();
        let mut new = old.clone();
        new.fill_rect(63, 63, 1, 1, Rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(changed(&old, &new), [(3, 3)]);
        let update = encode_update(&params, &old, &new, 1, 1 << 20).unwrap();
        // 15 skipped macroblocks, the I_PCM macroblock, nothing after it: the picture ends in the samples.
        assert!(update.len() > 385 && update.len() < 400, "{} bytes", update.len());
    }
}
