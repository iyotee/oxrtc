//! The CRC of a PSI section (ISO/IEC 13818-1 annex A): CRC-32 with the
//! polynomial `0x04C11DB7`, from `0xFFFFFFFF`, not reflected, not inverted.
//! One table lookup a byte: the demuxer checks every section it reads, and a
//! hostile stream may send them back to back.

#[allow(clippy::indexing_slicing)]
const fn table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static TABLE: [u32; 256] = table();

/// The CRC of `data`: written after a section, the CRC of the section and
/// its CRC together is 0.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    data.iter().fold(0xFFFF_FFFF, |crc: u32, byte| {
        let index = usize::from((crc >> 24) as u8 ^ *byte);
        (crc << 8) ^ TABLE.get(index).copied().unwrap_or(0)
    })
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn is_crc32_mpeg2() {
        // The check value of CRC-32/MPEG-2.
        assert_eq!(crc32(b"123456789"), 0x0376_E6E7);
        let mut section = b"any section".to_vec();
        section.extend_from_slice(&crc32(&section).to_be_bytes());
        assert_eq!(crc32(&section), 0);
    }
}
