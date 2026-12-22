//! What a G.726 encoder and decoder share: the tables of the four rates, the
//! 11-bit floating format the predictor multiplies in, and the state both
//! ends advance after every code word (the adaptive quantizer, the
//! two-pole six-zero predictor, the tone and transition detectors and the
//! speed control). Written from the recommendation's blocks (FMULT, FLOATA,
//! FUNCTW, FUNCTF, FILTD, FILTE, LIMB, LIMC, LIMD, TRIGB, UPA1, UPA2, UPB,
//! TONE, TRANS, SUBTC, MIX) and its arithmetic, and held to FFmpeg's
//! `adpcm_g726` bit for bit by `tests/g726.rs`.

use crate::g726::Rate;

/// One rate: the tables that depend on the size of the code word.
struct Tables {
    /// The quantizer's decision levels, in the log domain.
    quant: &'static [i32],
    /// The reconstruction level of each code, in the log domain; a level
    /// below zero is a difference of zero.
    recon: &'static [i32],
    /// The scale factor's weight of each code (FUNCTW) and the speed
    /// control's (FUNCTF, in units of 1/512... the table's own).
    weight: &'static [i32],
    speed: &'static [i32],
}

const T16: Tables =
    Tables { quant: &[260], recon: &[116, 365, 365, 116], weight: &[-22, 439, 439, -22], speed: &[0, 7, 7, 0] };
const T24: Tables = Tables {
    quant: &[7, 217, 330],
    recon: &[-32768, 135, 273, 373, 373, 273, 135, -32768],
    weight: &[-4, 30, 137, 582, 582, 137, 30, -4],
    speed: &[0, 1, 2, 7, 7, 2, 1, 0],
};
const T32: Tables = Tables {
    quant: &[-125, 79, 177, 245, 299, 348, 399],
    recon: &[-32768, 4, 135, 213, 273, 323, 373, 425, 425, 373, 323, 273, 213, 135, 4, -32768],
    weight: &[-12, 18, 41, 64, 112, 198, 355, 1122, 1122, 355, 198, 112, 64, 41, 18, -12],
    speed: &[0, 0, 0, 1, 1, 1, 3, 7, 7, 3, 1, 1, 1, 0, 0, 0],
};
const T40: Tables = Tables {
    quant: &[-122, -16, 67, 138, 197, 249, 297, 338, 377, 412, 444, 474, 501, 527, 552],
    recon: &[
        -32768, -66, 28, 104, 169, 224, 274, 318, 358, 395, 429, 459, 488, 514, 539, 566, 566, 539, 514, 488, 459, 429,
        395, 358, 318, 274, 224, 169, 104, 28, -66, -32768,
    ],
    weight: &[
        14, 14, 24, 39, 40, 41, 58, 100, 141, 179, 219, 280, 358, 440, 529, 696, 696, 529, 440, 358, 280, 219, 179,
        141, 100, 58, 41, 40, 39, 24, 14, 14,
    ],
    speed: &[0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 3, 4, 5, 6, 6, 6, 6, 5, 4, 3, 2, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
};

fn tables(rate: Rate) -> &'static Tables {
    match rate {
        Rate::K16 => &T16,
        Rate::K24 => &T24,
        Rate::K32 => &T32,
        Rate::K40 => &T40,
    }
}

fn at(table: &[i32], index: i32) -> i32 {
    usize::try_from(index).ok().and_then(|i| table.get(i)).copied().unwrap_or(0)
}

/// A value as FLOATA holds it: a sign, an exponent and a 6-bit mantissa.
#[derive(Debug, Clone, Copy)]
struct Float {
    negative: bool,
    exponent: i32,
    mantissa: i32,
}

impl Float {
    /// The format of `value`; a zero keeps the mantissa of the smallest
    /// magnitude and the sign given.
    fn of(value: i32, negative: bool) -> Self {
        let magnitude = value.unsigned_abs();
        if magnitude == 0 {
            return Self { negative, exponent: 0, mantissa: 32 };
        }
        let exponent = (32 - magnitude.leading_zeros()) as i32;
        Self { negative, exponent, mantissa: ((magnitude as i64) << 6 >> exponent) as i32 }
    }

    fn signed(value: i32) -> Self {
        Self::of(value, value < 0)
    }

    /// FMULT: the product of a coefficient and a signal, as an integer.
    fn times(self, other: Self) -> i32 {
        let exponent = self.exponent + other.exponent;
        let product = (self.mantissa * other.mantissa + 0x30) >> 4;
        let product = if exponent > 19 { product << (exponent - 19).min(20) } else { product >> (19 - exponent) };
        if self.negative != other.negative { -product } else { product }
    }
}

/// What both ends keep between two code words.
#[derive(Debug, Clone)]
pub(crate) struct State {
    rate: Rate,
    /// The slow and fast scale factors, and the step they give.
    yl: i32,
    yu: i32,
    y: i32,
    /// Short and long term averages of the speed weights, and the control.
    dms: i32,
    dml: i32,
    ap: i32,
    /// Pole and zero coefficients.
    a: [i32; 2],
    b: [i32; 6],
    /// The signs (+1, -1) of the last two partially reconstructed signals.
    pk: [i32; 2],
    /// The last quantized differences and reconstructed signals, floated.
    dq: [Float; 6],
    sr: [Float; 2],
    /// A tone was detected.
    td: bool,
    /// The estimate of the next sample, and its zero part.
    se: i32,
    sez: i32,
}

/// The sign of `value` as -1, 0 or 1.
fn sign(value: i32) -> i32 {
    value.signum()
}

impl State {
    pub(crate) fn new(rate: Rate) -> Self {
        Self {
            rate,
            yl: 34816,
            yu: 544,
            y: 544,
            dms: 0,
            dml: 0,
            ap: 0,
            a: [0; 2],
            b: [0; 6],
            pk: [1; 2],
            dq: [Float::of(0, false); 6],
            sr: [Float::of(0, false); 2],
            td: false,
            se: 0,
            sez: 0,
        }
    }

    /// Bits in a code word.
    pub(crate) fn rate_bits(&self) -> u8 {
        self.rate.bits()
    }

    /// The estimate of the sample about to be coded.
    pub(crate) fn estimate(&self) -> i32 {
        self.se
    }

    /// The quantizer: the code word of the difference `d`.
    pub(crate) fn quantize(&self, d: i32) -> i32 {
        let levels = tables(self.rate).quant;
        let (negative, magnitude) = (d < 0, d.abs());
        let exponent = if magnitude == 0 { 0 } else { 31 - magnitude.leading_zeros() as i32 };
        let log = (exponent << 7) + (((magnitude << 7) >> exponent) & 0x7F) - (self.y >> 2);
        let mut code = levels.iter().position(|&level| level >= log).unwrap_or(levels.len()) as i32;
        let mask = (1 << self.rate.bits()) - 1;
        if negative {
            code = !code;
        }
        if self.rate != Rate::K16 && code == 0 {
            code = mask;
        }
        code & mask
    }

    /// The decoder's step for the code word `code`: the reconstructed
    /// signal (before the 16-bit bound, four times too small), after which
    /// the state is advanced.
    pub(crate) fn advance(&mut self, code: i32) -> i32 {
        let negative = code >> (self.rate.bits() - 1) != 0;
        let log = at(tables(self.rate).recon, code) + (self.y >> 2);
        let level = if log < 0 { 0 } else { (128 + (log & 127)) << ((log >> 7) & 15) >> 7 };
        // TRANS: a difference above the threshold ends a tone.
        let (int, frac) = (self.yl >> 15, (self.yl >> 10) & 0x1F);
        let threshold = if int > 9 { 0x1F << 10 } else { (0x20 + frac) << int };
        let transition = self.td && level > (3 * threshold) >> 2;
        let dq = if negative { -level } else { level };
        let signal = self.se + dq;
        let pk0 = sign(self.sez + dq);
        let dq0 = sign(dq);
        if transition {
            self.a = [0; 2];
            self.b = [0; 6];
        } else {
            let fa1 = ((-self.a[0] * self.pk[0] * pk0) >> 5).clamp(-256, 255);
            let a2 = self.a[1] + 128 * pk0 * self.pk[1] + fa1 - (self.a[1] >> 7);
            self.a[1] = a2.clamp(-12288, 12288);
            let a1 = self.a[0] + 192 * pk0 * self.pk[0] - (self.a[0] >> 8);
            let limit = 15360 - self.a[1];
            self.a[0] = a1.clamp(-limit, limit);
            for (b, old) in self.b.iter_mut().zip(&self.dq) {
                let same = if old.negative { -1 } else { 1 };
                *b += 128 * dq0 * same - (*b >> 8);
            }
        }
        self.pk = [if pk0 == 0 { 1 } else { pk0 }, self.pk[0]];
        self.sr = [Float::signed(signal), self.sr[0]];
        self.dq.rotate_right(1);
        self.dq[0] = Float::of(dq, negative);
        self.td = self.a[1] < -11776;
        // The speed control.
        let speed = at(tables(self.rate).speed, code);
        self.dms += (speed << 4) + ((-self.dms) >> 5);
        self.dml += (speed << 4) + ((-self.dml) >> 7);
        if transition {
            self.ap = 256;
        } else {
            self.ap += (-self.ap) >> 4;
            if self.y <= 1535 || self.td || ((self.dms << 2) - self.dml).abs() >= (self.dml >> 3) {
                self.ap += 0x20;
            }
        }
        // The scale factors, and the step of the next sample.
        self.yu = (self.y + at(tables(self.rate).weight, code) + ((-self.y) >> 5)).clamp(544, 5120);
        self.yl += self.yu + ((-self.yl) >> 6);
        let al = if self.ap >= 256 { 64 } else { self.ap >> 2 };
        self.y = (self.yl + (self.yu - (self.yl >> 6)) * al) >> 6;
        // The estimate of the next sample.
        let zero: i32 = self.b.iter().zip(&self.dq).map(|(&b, &dq)| Float::signed(b >> 2).times(dq)).sum();
        self.sez = zero >> 1;
        let poles: i32 = self.a.iter().zip(&self.sr).map(|(&a, &sr)| Float::signed(a >> 2).times(sr)).sum();
        self.se = (zero + poles) >> 1;
        signal
    }
}
