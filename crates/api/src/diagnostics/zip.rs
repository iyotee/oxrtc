//! A zip archive written by hand, stored entries only (F21D4): no dependency
//! for a file that is read by a person, once, with `unzip` or a file manager.
//!
//! Nothing is compressed and nothing is Zip64: the support bundle is capped at
//! 8 MiB and holds a dozen entries, so every size and offset fits the plain
//! format's 32 bits, and a name is bounded below. File names are UTF-8 (flag
//! bit 11). The time stamp is the DOS epoch (1980-01-01): the bundle says when
//! it was made in its own `README.txt`, and a fixed stamp makes two bundles of
//! the same state byte-identical.

/// Most entries; far more than the bundle holds.
pub(crate) const MAX_ENTRIES: usize = 1024;
/// Longest entry name, in bytes.
pub(crate) const MAX_NAME: usize = 255;

/// CRC-32 (IEEE 802.3, the polynomial zip uses), bitwise: the entries are
/// small and written once.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// An archive being written.
#[derive(Debug, Default)]
pub(crate) struct Zip {
    body: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
}

/// Why an entry was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZipError {
    /// The name is empty, too long, or holds a path separator, a control
    /// character or `..`.
    Name,
    /// Too many entries, or an entry or the archive too large for the plain
    /// format.
    Size,
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

impl Zip {
    /// An empty archive.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds a file. The name is a plain file name: no directory, so that
    /// unpacking cannot write outside the folder it is unpacked in.
    pub(crate) fn add(&mut self, name: &str, data: &[u8]) -> Result<(), ZipError> {
        let bad_name = name.is_empty()
            || name.len() > MAX_NAME
            || name.contains("..")
            || name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
        if bad_name {
            return Err(ZipError::Name);
        }
        let size = u32::try_from(data.len()).map_err(|_| ZipError::Size)?;
        let offset = u32::try_from(self.body.len()).map_err(|_| ZipError::Size)?;
        if usize::from(self.entries) >= MAX_ENTRIES || self.body.len().saturating_add(data.len()) > (1 << 30) {
            return Err(ZipError::Size);
        }
        let crc = crc32(data);
        // The name's length is at most 255 and fits.
        let name_len = u16::try_from(name.len()).map_err(|_| ZipError::Name)?;

        // Local file header.
        put32(&mut self.body, 0x0403_4b50);
        put16(&mut self.body, 20); // version needed
        put16(&mut self.body, 0x0800); // UTF-8 name
        put16(&mut self.body, 0); // stored
        put16(&mut self.body, 0); // time 00:00:00
        put16(&mut self.body, 0x0021); // date 1980-01-01
        put32(&mut self.body, crc);
        put32(&mut self.body, size);
        put32(&mut self.body, size);
        put16(&mut self.body, name_len);
        put16(&mut self.body, 0); // extra
        self.body.extend_from_slice(name.as_bytes());
        self.body.extend_from_slice(data);

        // Central directory header.
        put32(&mut self.central, 0x0201_4b50);
        put16(&mut self.central, 20); // made by
        put16(&mut self.central, 20); // needed
        put16(&mut self.central, 0x0800);
        put16(&mut self.central, 0);
        put16(&mut self.central, 0);
        put16(&mut self.central, 0x0021);
        put32(&mut self.central, crc);
        put32(&mut self.central, size);
        put32(&mut self.central, size);
        put16(&mut self.central, name_len);
        put16(&mut self.central, 0); // extra
        put16(&mut self.central, 0); // comment
        put16(&mut self.central, 0); // disk
        put16(&mut self.central, 0); // internal attributes
        put32(&mut self.central, 0); // external attributes
        put32(&mut self.central, offset);
        self.central.extend_from_slice(name.as_bytes());
        self.entries += 1;
        Ok(())
    }

    /// The finished archive.
    pub(crate) fn finish(self) -> Result<Vec<u8>, ZipError> {
        let start = u32::try_from(self.body.len()).map_err(|_| ZipError::Size)?;
        let length = u32::try_from(self.central.len()).map_err(|_| ZipError::Size)?;
        let mut out = self.body;
        out.extend_from_slice(&self.central);
        put32(&mut out, 0x0605_4b50);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put16(&mut out, self.entries);
        put16(&mut out, self.entries);
        put32(&mut out, length);
        put32(&mut out, start);
        put16(&mut out, 0); // comment
        Ok(out)
    }
}

#[cfg(test)]
#[path = "zip_tests.rs"]
mod tests;
