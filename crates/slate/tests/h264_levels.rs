//! Every pattern of levels a predicted macroblock can carry, read by real
//! FFmpeg: the `coeff_token`, level, `total_zeros` and `run_before` codes of
//! `h264/cavlc.rs` are right only if a decoder turns them back into exactly
//! the samples of the canvas. Skipped when FFmpeg is absent; where
//! `OXRTC_NO_SKIP` is set (CI) a skip is a failure.
#![allow(missing_docs, dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

#[path = "support/h264.rs"]
mod support;

use std::collections::BTreeSet;

use oxrtc_slate::canvas::{Canvas, Rgb};
use oxrtc_slate::h264::Params;
use oxrtc_slate::h264::bitwriter::{BitWriter, nal_unit};
use oxrtc_slate::h264::dc;
use oxrtc_slate::h264::params::LOG2_MAX_FRAME_NUM;
use oxrtc_slate::h264::picture::encode_idr;
use oxrtc_slate::h264::update::encode_update;
use support::{annexb, decode, visible};

const WIDTH: usize = 640;
const HEIGHT: usize = 368;
const BASE: u8 = 128;

/// A small deterministic generator (xorshift), so that a failure repeats.
struct Random(u64);

impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    /// A value within `spread` of `BASE`.
    fn near(&mut self, spread: u8) -> u8 {
        BASE - spread + u8::try_from(self.next(2 * u64::from(spread) + 1)).unwrap()
    }
}

/// Repaints macroblock (`mx`, `my`): greys a hair apart (levels of one and two), any colours
/// (large levels and chroma), tints a hair apart, ink off the grid (`I_PCM`), or plain.
fn repaint(canvas: &mut Canvas, random: &mut Random, mx: usize, my: usize) {
    let (x, y) = (mx * 16, my * 16);
    let kind = random.next(8);
    canvas.fill_rect(x, y, 16, 16, Rgb(BASE, BASE, BASE));
    for (dx, dy) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
        let colour = match kind {
            0..=2 => {
                let v = random.near(1 + u8::try_from(kind).unwrap());
                Rgb(v, v, v)
            }
            3 => Rgb(random.near(127), random.near(127), random.near(127)),
            4 => Rgb(random.near(4), BASE, random.near(4)),
            // Two values a macroblock: the sparse patterns (one level, zeros below it).
            5 => {
                let v = if random.next(2) == 0 { BASE } else { 200 };
                Rgb(v, v, v)
            }
            _ => continue,
        };
        canvas.fill_rect(x + dx, y + dy, 8, 8, colour);
    }
    // Opposite corners alike: the diagonal pattern, the level furthest along the scan.
    if kind == 6 {
        canvas.fill_rect(x, y, 8, 8, Rgb(200, 200, 200));
        canvas.fill_rect(x + 8, y + 8, 8, 8, Rgb(200, 200, 200));
    }
    if kind == 7 && random.next(3) == 0 {
        canvas.fill_rect(x + 3, y + 5, 7, 4, Rgb(250, 250, 250));
    }
}

/// The (`TotalCoeff`, `TrailingOnes`, `total_zeros`) of a block.
fn shape(levels: &[i32]) -> (usize, usize, usize) {
    let total = levels.iter().filter(|l| **l != 0).count();
    let ones = levels.iter().rev().filter(|l| **l != 0).take(3).take_while(|l| l.unsigned_abs() == 1).count();
    let last = levels.iter().rposition(|l| *l != 0).map_or(0, |at| at + 1);
    (total, ones, last - total)
}

#[tokio::test]
async fn every_pattern_of_levels_decodes_to_the_canvas() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let params = Params::after_camera(None, (WIDTH as u32, HEIGHT as u32));
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut canvas = Canvas::new(WIDTH, HEIGHT, Rgb(BASE, BASE, BASE)).unwrap();
    let (mbw, mbh) = (WIDTH / 16, HEIGHT / 16);
    let (mut luma, mut chroma) = (BTreeSet::new(), BTreeSet::new());
    let mut stream = annexb(&[&params.sps_nal(), &params.pps_nal()]);
    let mut expected = Vec::new();
    for group in 0..6 {
        for my in 0..mbh {
            for mx in 0..mbw {
                repaint(&mut canvas, &mut random, mx, my);
            }
        }
        let mut previous = canvas.clone();
        stream.extend(annexb(&[&encode_idr(&params, &canvas, group, 1 << 22).unwrap()]));
        expected.push(visible(&canvas));
        for picture in 1..6 {
            for _ in 0..mbw * mbh / 2 {
                let (mx, my) = (random.next(mbw as u64) as usize, random.next(mbh as u64) as usize);
                repaint(&mut canvas, &mut random, mx, my);
            }
            let nal = encode_update(&params, &previous, &canvas, picture, 1 << 22).unwrap();
            stream.extend(annexb(&[&nal]));
            expected.push(visible(&canvas));
            previous = canvas.clone();
        }
        for my in 0..mbh {
            for mx in 0..mbw {
                if let Some(found) = dc::levels(&canvas, mx, my) {
                    luma.insert(shape(&found.luma));
                    chroma.insert(shape(&found.cb));
                    chroma.insert(shape(&found.cr));
                }
            }
        }
    }
    let file = dir.path().join("levels.h264");
    std::fs::write(&file, &stream).unwrap();
    let decoded = decode(dir.path(), &file).await;
    let size = WIDTH * HEIGHT * 3 / 2;
    assert_eq!(decoded.len(), size * expected.len());
    for (n, (got, want)) in decoded.chunks(size).zip(&expected).enumerate() {
        assert!(got == want.as_slice(), "picture {n} is not its canvas");
    }
    // The four levels of flat quadrants have one parity, so there is a trailing one only when all
    // four are there: every such count was met.
    let counts = [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (4, 1), (4, 2), (4, 3)];
    for (name, seen) in [("luma", &luma), ("chroma", &chroma)] {
        for (total, ones) in counts {
            assert!(
                seen.iter().any(|s| (s.0, s.1) == (total, ones)),
                "{name}: no block of {total} levels, {ones} ones"
            );
        }
    }
}

/// The zigzag of 8.4.2 as (horizontal, vertical) frequency.
const ZIGZAG: [(usize, usize); 16] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (0, 2),
    (1, 1),
    (2, 0),
    (3, 0),
    (2, 1),
    (1, 2),
    (0, 3),
    (1, 3),
    (2, 2),
    (3, 1),
    (3, 2),
    (2, 3),
    (3, 3),
];

/// The 32 x 16 picture a decoder makes of `levels` in the right macroblock beside a grey one: the
/// inverse transforms of 8.5.10 and 8.5.11 at the slate's quantisers, on a prediction of 128.
fn reconstructed(levels: &dc::DcLevels) -> Vec<u8> {
    const H: [[i32; 4]; 4] = [[1, 1, 1, 1], [1, 1, -1, -1], [1, -1, -1, 1], [1, -1, 1, -1]];
    let sample = |f: i32| u8::try_from((128 + ((16 * f + 32) >> 6)).clamp(0, 255)).unwrap();
    let mut c = [[0; 4]; 4];
    for (level, (x, y)) in levels.luma.iter().zip(ZIGZAG) {
        c[y][x] = *level;
    }
    let f = |row: usize, column: usize| {
        (0..4).flat_map(|y| (0..4).map(move |x| (y, x))).map(|(y, x)| H[row][y] * c[y][x] * H[x][column]).sum()
    };
    let mut out = Vec::new();
    for y in 0..16 {
        out.extend((0..32).map(|x| if x < 16 { 128 } else { sample(f(y / 4, (x - 16) / 4)) }));
    }
    for [a, b, c, d] in [levels.cb, levels.cr] {
        let f = [[a + b + c + d, a - b + c - d], [a + b - c - d, a - b - c + d]];
        for y in 0..8 {
            out.extend((0..16).map(|x| if x < 8 { 128 } else { sample(f[y / 4][(x - 8) / 4]) }));
        }
    }
    out
}

/// `total` levels, at most four zeros among and below them, of the sizes that change the code.
fn block(random: &mut Random, total: usize, length: usize) -> Vec<i32> {
    const SIZES: [i32; 16] = [1, 1, 1, 1, 2, 3, 4, 7, 8, 13, 16, 17, 40, 100, 300, 876];
    let mut levels = vec![0; length];
    let mut left = total;
    while left > 0 {
        let at = random.next((total + 4).min(length) as u64) as usize;
        if levels[at] == 0 {
            let size = SIZES[random.next(16) as usize];
            levels[at] = if random.next(2) == 0 { size } else { -size };
            left -= 1;
        }
    }
    // A conforming stream keeps the scaled coefficients (16 times the sum) within 16 bits (7.4.5.3).
    if levels.iter().map(|l| l.unsigned_abs()).sum::<u32>() > 2000 {
        return block(random, total, length);
    }
    levels
}

/// An IDR picture of two macroblocks: a grey one (`I_PCM`, or predicted with no level, which
/// is what the second one's `coeff_token` table depends on) and one of `levels`.
fn two_macroblocks(params: &Params, id: u32, pcm: bool, levels: &dc::DcLevels) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(0); // first_mb_in_slice
    w.ue(7); // slice_type: I
    w.ue(u32::from(params.pps_id));
    w.bits(0, LOG2_MAX_FRAME_NUM);
    w.ue(id);
    w.bit(false);
    w.bit(false);
    w.se(0); // slice_qp_delta
    w.ue(1); // disable_deblocking_filter_idc
    if pcm {
        w.ue(25);
        w.align_zero();
        w.bytes(&[128; 384]);
    } else {
        assert!(dc::write(&mut w, 0, false, &dc::DcLevels::default()));
    }
    assert!(dc::write(&mut w, 0, pcm, levels), "{levels:?}");
    nal_unit(2, 5, &w.finish())
}

#[tokio::test]
async fn every_code_the_writer_has_is_read_back_by_the_decoder() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let params = Params::after_camera(None, (32, 16));
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let mut stream = annexb(&[&params.sps_nal(), &params.pps_nal()]);
    let mut expected = Vec::new();
    for n in 0..3000u32 {
        let mut levels = dc::DcLevels::default();
        let count = |random: &mut Random| random.next(5) as usize;
        let total = count(&mut random);
        levels.luma.copy_from_slice(&block(&mut random, total, 16));
        let total = count(&mut random);
        levels.cb.copy_from_slice(&block(&mut random, total, 4));
        let total = count(&mut random);
        levels.cr.copy_from_slice(&block(&mut random, total, 4));
        stream.extend(annexb(&[&two_macroblocks(&params, n % 2, n % 3 == 0, &levels)]));
        expected.push(reconstructed(&levels));
    }
    let file = dir.path().join("codes.h264");
    std::fs::write(&file, &stream).unwrap();
    let decoded = decode(dir.path(), &file).await;
    let size = 32 * 16 * 3 / 2;
    assert_eq!(decoded.len(), size * expected.len());
    for (n, (got, want)) in decoded.chunks(size).zip(&expected).enumerate() {
        assert!(got == want.as_slice(), "picture {n} is not the reconstruction of its levels");
    }
}
