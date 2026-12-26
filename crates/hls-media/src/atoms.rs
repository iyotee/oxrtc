//! The box layer of ISO/IEC 14496-12: a bounded cursor, and an iterator over
//! the boxes of one level that holds every size to the bytes it was given.

use crate::InitError;

/// A big-endian reader over a slice. Every read is checked and names what it
/// was reading when it ran out.
#[derive(Clone)]
pub(crate) struct Cur<'a> {
    data: &'a [u8],
    at: usize,
    what: &'static str,
}

impl<'a> Cur<'a> {
    pub(crate) fn new(data: &'a [u8], what: &'static str) -> Self {
        Self { data, at: 0, what }
    }

    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], InitError> {
        let end = self.at.checked_add(n).ok_or(InitError::Short(self.what))?;
        let out = self.data.get(self.at..end).ok_or(InitError::Short(self.what))?;
        self.at = end;
        Ok(out)
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<(), InitError> {
        self.take(n).map(|_| ())
    }

    pub(crate) fn rest(&mut self) -> &'a [u8] {
        let out = self.data.get(self.at..).unwrap_or_default();
        self.at = self.data.len();
        out
    }

    pub(crate) fn left(&self) -> usize {
        self.data.len().saturating_sub(self.at)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, InitError> {
        self.take(1)?.first().copied().ok_or(InitError::Short(self.what))
    }

    pub(crate) fn u16(&mut self) -> Result<u16, InitError> {
        let b: [u8; 2] = self.take(2)?.try_into().map_err(|_| InitError::Short(self.what))?;
        Ok(u16::from_be_bytes(b))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, InitError> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| InitError::Short(self.what))?;
        Ok(u32::from_be_bytes(b))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, InitError> {
        let b: [u8; 8] = self.take(8)?.try_into().map_err(|_| InitError::Short(self.what))?;
        Ok(u64::from_be_bytes(b))
    }

    pub(crate) fn i32(&mut self) -> Result<i32, InitError> {
        self.u32().map(|v| i32::from_be_bytes(v.to_be_bytes()))
    }

    pub(crate) fn i64(&mut self) -> Result<i64, InitError> {
        self.u64().map(|v| i64::from_be_bytes(v.to_be_bytes()))
    }

    pub(crate) fn fourcc(&mut self) -> Result<[u8; 4], InitError> {
        self.take(4)?.try_into().map_err(|_| InitError::Short(self.what))
    }

    /// A full box's version and 24-bit flags.
    pub(crate) fn full(&mut self) -> Result<(u8, u32), InitError> {
        let version = self.u8()?;
        let b = self.take(3)?;
        let flags = b.iter().fold(0u32, |acc, &x| (acc << 8) | u32::from(x));
        Ok((version, flags))
    }
}

/// One box: its type and what follows its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Atom<'a> {
    pub(crate) kind: [u8; 4],
    pub(crate) body: &'a [u8],
}

/// The boxes of one level, in order. A size of 0 runs to the end of the
/// input, a size of 1 is followed by a 64-bit one; a box that does not fit in
/// what is left, or is shorter than its own header, ends the walk with an
/// error and nothing after it is read.
pub(crate) struct Atoms<'a> {
    cur: Cur<'a>,
    what: &'static str,
    failed: bool,
}

pub(crate) fn atoms<'a>(data: &'a [u8], what: &'static str) -> Atoms<'a> {
    Atoms { cur: Cur::new(data, what), what, failed: false }
}

impl<'a> Iterator for Atoms<'a> {
    type Item = Result<Atom<'a>, InitError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.cur.left() == 0 {
            return None;
        }
        let item = self.read();
        self.failed = item.is_err();
        Some(item)
    }
}

impl<'a> Atoms<'a> {
    fn read(&mut self) -> Result<Atom<'a>, InitError> {
        let size = self.cur.u32()?;
        let kind = self.cur.fourcc()?;
        let (size, header) = match size {
            0 => (None, 8usize),
            1 => (Some(self.cur.u64()?), 16),
            n => (Some(u64::from(n)), 8),
        };
        let body_len = match size {
            None => self.cur.left(),
            Some(total) => {
                let total = usize::try_from(total).map_err(|_| InitError::BoxSize(self.what))?;
                total.checked_sub(header).ok_or(InitError::BoxSize(self.what))?
            }
        };
        let body = self.cur.take(body_len)?;
        Ok(Atom { kind, body })
    }
}

/// The first box of `kind` among `data`'s boxes.
pub(crate) fn find<'a>(data: &'a [u8], kind: &[u8; 4], what: &'static str) -> Result<Option<Atom<'a>>, InitError> {
    for atom in atoms(data, what) {
        let atom = atom?;
        if &atom.kind == kind {
            return Ok(Some(atom));
        }
    }
    Ok(None)
}
