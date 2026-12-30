//! Time unit conversion that cannot overflow.

/// `value * to / from`, rounded toward negative infinity, computed in 128 bits
/// so that no product of two 64-bit numbers can overflow (MediaMTX's
/// `multiplyAndDivide` splits the quotient and the remainder to the same end).
/// A result outside `i64` saturates; a zero `from` gives 0 (a track with no
/// timescale has no time).
pub(crate) fn rescale(value: i128, from: u32, to: u32) -> i64 {
    if from == 0 {
        return 0;
    }
    let scaled = value.saturating_mul(i128::from(to)).div_euclid(i128::from(from));
    i64::try_from(scaled).unwrap_or(if scaled < 0 { i64::MIN } else { i64::MAX })
}

#[cfg(test)]
mod tests {
    use super::rescale;

    #[test]
    fn exact_where_a_64_bit_product_would_overflow() {
        // 2^62 ticks at 90 kHz to a 48 kHz clock: the product is 2^62 * 48000.
        let ticks = 1i128 << 62;
        assert_eq!(rescale(ticks, 90_000, 48_000), i64::try_from(ticks * 48_000 / 90_000).unwrap());
    }

    #[test]
    fn rounds_toward_negative_infinity() {
        assert_eq!(rescale(1, 3, 1), 0);
        assert_eq!(rescale(-1, 3, 1), -1);
        assert_eq!(rescale(90_000, 90_000, 48_000), 48_000);
    }

    #[test]
    fn saturates_and_survives_a_zero_timescale() {
        assert_eq!(rescale(i128::MAX, 1, u32::MAX), i64::MAX);
        assert_eq!(rescale(i128::MIN, 1, u32::MAX), i64::MIN);
        assert_eq!(rescale(5, 0, 90_000), 0);
    }
}
