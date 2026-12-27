//! The VP9 level (specification Annex A, "Levels"): the lowest level whose limits
//! on picture size, luma sample rate and picture dimension hold the stream.
//!
//! A level also bounds the bit rate, the compression ratio and the number of
//! tile columns; a gateway sees the first two limits' inputs only (the picture
//! and the frame rate), so what it writes into a `vpcC` or a codec string is an
//! **estimate from the picture size and rate**: the lowest level that does not
//! contradict them. A browser's `isTypeSupported` reads the level as an upper
//! bound on what the decoder must handle, so under-stating it is the error to
//! avoid: the estimate rounds the rate **up**.

/// One row of Annex A's table 3: the level times ten, the maximum luma sample
/// rate (samples per second) and the maximum luma picture size (samples).
const LEVELS: [(u8, u64, u64); 14] = [
    (10, 829_440, 36_864),
    (11, 2_764_800, 73_728),
    (20, 4_608_000, 122_880),
    (21, 9_216_000, 245_760),
    (30, 20_736_000, 552_960),
    (31, 36_864_000, 983_040),
    (40, 83_558_400, 2_228_224),
    (41, 160_432_128, 2_228_224),
    (50, 311_951_360, 8_912_896),
    (51, 588_251_136, 8_912_896),
    (52, 1_176_502_272, 8_912_896),
    (60, 1_176_502_272, 35_651_584),
    (61, 2_353_004_544, 35_651_584),
    (62, 4_706_009_088, 35_651_584),
];

/// The frame rate assumed when a stream does not say one (`fps` 0): a camera's
/// usual ceiling.
pub const DEFAULT_FPS: u32 = 30;

/// The highest level there is, what a picture beyond every limit is given.
pub const MAX_LEVEL: u8 = 62;

/// The level times ten (10, 11, 20, 21, 30, 31, 40, 41, 50, 51, 52, 60, 61, 62)
/// that a `width` x `height` picture at `fps` pictures a second needs: the lowest
/// whose sample rate, picture size and picture dimensions (no side above
/// `sqrt(8 * MaxPictureSize)`) the stream meets. `fps` 0 means "unknown" and is
/// read as [`DEFAULT_FPS`]. A stream beyond level 6.2 is given 6.2.
pub fn level_for(width: u32, height: u32, fps: u32) -> u8 {
    let fps = if fps == 0 { DEFAULT_FPS } else { fps };
    let picture = u64::from(width) * u64::from(height);
    let rate = picture.saturating_mul(u64::from(fps));
    let longest = u64::from(width.max(height));
    LEVELS
        .iter()
        .find(|&&(_, max_rate, max_picture)| {
            rate <= max_rate && picture <= max_picture && longest * longest <= 8 * max_picture
        })
        .map_or(MAX_LEVEL, |&(level, ..)| level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_of_a_camera_land_on_the_level_the_table_gives() {
        assert_eq!(level_for(640, 360, 25), 21);
        assert_eq!(level_for(1280, 720, 25), 31);
        assert_eq!(level_for(1920, 1080, 30), 40);
        assert_eq!(level_for(1920, 1080, 60), 41);
        assert_eq!(level_for(3840, 2160, 30), 50);
        assert_eq!(level_for(3840, 2160, 60), 51);
        assert_eq!(level_for(352, 288, 15), 20);
        assert_eq!(level_for(320, 200, 15), 11);
        assert_eq!(level_for(176, 144, 15), 10);
    }

    #[test]
    fn an_unknown_rate_is_read_as_thirty() {
        assert_eq!(level_for(1920, 1080, 0), level_for(1920, 1080, 30));
    }

    #[test]
    fn a_long_thin_picture_needs_the_level_that_allows_its_side() {
        // 2000x10 is a small picture but its long side is past level 2.1's sqrt(8 * 245760) = 1402.
        assert_eq!(level_for(2000, 10, 1), 30);
        assert_eq!(level_for(1_000_000, 1, 1), MAX_LEVEL);
    }

    #[test]
    fn a_picture_beyond_every_limit_is_the_highest_level() {
        assert_eq!(level_for(16_384, 16_384, 60), MAX_LEVEL);
        assert_eq!(level_for(u32::MAX, u32::MAX, u32::MAX), MAX_LEVEL);
    }

    #[test]
    fn the_levels_never_go_down_as_the_stream_grows() {
        let mut last = 0;
        for (w, h) in [(160, 90), (320, 180), (640, 360), (1280, 720), (1920, 1080), (3840, 2160), (7680, 4320)] {
            let level = level_for(w, h, 30);
            assert!(level >= last, "{w}x{h}");
            last = level;
        }
    }
}
