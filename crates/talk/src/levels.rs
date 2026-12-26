//! The level meter of a line: the peak and the RMS of each 100 ms of what the
//! speaker is given, for the interface's meter and the line's listing.

/// The sound a meter window spans.
pub const WINDOW_MS: u32 = 100;

/// Peak and RMS per 100 ms.
#[derive(Debug, Clone)]
pub struct Levels {
    window: usize,
    seen: usize,
    peak: u16,
    sum: u128,
    last_peak: u16,
    last_rms: u16,
}

impl Levels {
    /// A meter for sound at `rate` samples a second.
    #[must_use]
    pub fn new(rate: u32) -> Self {
        Self { window: (rate / 1000 * WINDOW_MS).max(1) as usize, seen: 0, peak: 0, sum: 0, last_peak: 0, last_rms: 0 }
    }

    /// Takes samples.
    pub fn push(&mut self, samples: &[i16]) {
        for &sample in samples {
            let magnitude = sample.unsigned_abs().min(32_767);
            self.peak = self.peak.max(magnitude);
            self.sum += u128::from(u32::from(magnitude) * u32::from(magnitude));
            self.seen += 1;
            if self.seen >= self.window {
                self.last_peak = self.peak;
                self.last_rms = isqrt(self.sum / self.seen as u128);
                self.seen = 0;
                self.peak = 0;
                self.sum = 0;
            }
        }
    }

    /// The peak of the last whole 100 ms, 0 to 32767.
    #[must_use]
    #[allow(clippy::misnamed_getters)]
    pub fn peak(&self) -> u16 {
        self.last_peak
    }

    /// The RMS of the last whole 100 ms, 0 to 32767.
    #[must_use]
    pub fn rms(&self) -> u16 {
        self.last_rms
    }
}

/// The integer square root, by bisection: the RMS needs no float.
fn isqrt(value: u128) -> u16 {
    let (mut low, mut high) = (0u128, 32_768u128);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if mid * mid <= value {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    u16::try_from(low.min(32_767)).unwrap_or(32_767)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_wave_has_equal_peak_and_rms() {
        let mut levels = Levels::new(8000);
        let wave: Vec<i16> = (0..800).map(|i| if i % 2 == 0 { 10_000 } else { -10_000 }).collect();
        levels.push(&wave);
        assert_eq!((levels.peak(), levels.rms()), (10_000, 10_000));
    }

    #[test]
    fn the_meter_reports_whole_windows_only() {
        let mut levels = Levels::new(8000);
        levels.push(&[20_000; 799]);
        assert_eq!(levels.peak(), 0, "not a whole 100 ms yet");
        levels.push(&[i16::MIN]);
        assert_eq!(levels.peak(), 32_767);
        levels.push(&[0; 800]);
        assert_eq!((levels.peak(), levels.rms()), (0, 0));
    }

    #[test]
    fn a_sine_has_an_rms_of_its_peak_over_root_two() {
        let mut levels = Levels::new(16_000);
        let wave: Vec<i16> = (0..1600)
            .map(|i| ((f64::from(i) * 1000.0 / 16_000.0 * std::f64::consts::TAU).sin() * 20_000.0) as i16)
            .collect();
        levels.push(&wave);
        assert!((19_900..=20_000).contains(&levels.peak()));
        assert!((14_000..=14_300).contains(&levels.rms()), "{}", levels.rms());
    }
}
