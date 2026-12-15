//! Reading boxes (ISO/IEC 14496-12) out of a byte slice: a cursor that never
//! indexes, and the walk of one level of boxes. Written for the reader apart
//! from the writer's `BoxWriter`: it shares nothing with it.

use super::ReadError;

/// Most boxes one level of a header may hold before the walk gives up: a
/// hostile `moov` cannot make it long.
pub(super) const MAX_CHILDREN: usize = 4096;

/// A position in a slice.
#[derive(Debug, Clone)]
pub(super) struct Cur<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cur<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(super) fn take(&mut self, n: usize) -> Result<&'a [u8], ReadError> {
        let end = self.at.checked_add(n).ok_or_else(ReadError::short)?;
        let out = self.data.get(self.at..end).ok_or_else(ReadError::short)?;
        self.at = end;
        Ok(out)
    }

    /// Everything that is left.
    pub(super) fn remainder(&mut self) -> &'a [u8] {
        let out = self.data.get(self.at..).unwrap_or_default();
        self.at = self.data.len();
        out
    }

    pub(super) fn skip(&mut self, n: usize) -> Result<(), ReadError> {
        self.take(n).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ReadError> {
        self.take(N)?.first_chunk::<N>().copied().ok_or_else(ReadError::short)
    }

    pub(super) fn u8(&mut self) -> Result<u8, ReadError> {
        self.array::<1>().map(|[b]| b)
    }

    pub(super) fn u16(&mut self) -> Result<u16, ReadError> {
        self.array().map(u16::from_be_bytes)
    }

    pub(super) fn u32(&mut self) -> Result<u32, ReadError> {
        self.array().map(u32::from_be_bytes)
    }

    pub(super) fn i32(&mut self) -> Result<i32, ReadError> {
        self.array().map(i32::from_be_bytes)
    }

    pub(super) fn u64(&mut self) -> Result<u64, ReadError> {
        self.array().map(u64::from_be_bytes)
    }

    pub(super) fn fourcc(&mut self) -> Result<[u8; 4], ReadError> {
        self.array()
    }

    /// A full box's version and 24 bits of flags.
    pub(super) fn version_flags(&mut self) -> Result<(u8, u32), ReadError> {
        let word = self.u32()?;
        Ok(((word >> 24) as u8, word & 0x00ff_ffff))
    }
}

/// One box found in a slice.
#[derive(Debug, Clone, Copy)]
pub(super) struct BoxRef<'a> {
    pub kind: [u8; 4],
    /// What follows the header.
    pub body: &'a [u8],
    /// Offset of the box's first byte (the slice's `base` added).
    pub start: usize,
    /// Offset of the byte after the box.
    pub end: usize,
}

/// The box at the start of `data`; `base` is `data`'s own offset in the file.
/// A size of 0 means "to the end of `data`"; a size that does not fit in `data`
/// is an error here (the caller of a whole-`moov` walk has all of it).
pub(super) fn parse_box(data: &[u8], base: usize) -> Result<BoxRef<'_>, ReadError> {
    let mut c = Cur::new(data);
    let size = u64::from(c.u32()?);
    let kind = c.fourcc()?;
    let (size, header) = match size {
        0 => (data.len() as u64, 8usize),
        1 => (c.u64()?, 16),
        n => (n, 8),
    };
    let size = usize::try_from(size).map_err(|_| ReadError::invalid("box", "a size over the address space"))?;
    if size < header {
        return Err(ReadError::invalid("box", "shorter than its header"));
    }
    let body = data.get(header..size).ok_or_else(|| ReadError::invalid("box", "longer than its parent"))?;
    Ok(BoxRef { kind, body, start: base, end: base.saturating_add(size) })
}

/// The boxes of one level, in order. An error ends the walk (it is yielded
/// once); at most [`MAX_CHILDREN`] are yielded.
pub(super) struct Children<'a> {
    data: &'a [u8],
    base: usize,
    at: usize,
    count: usize,
    failed: bool,
}

/// Walks the boxes in `data`, whose first byte is at `base` in the file.
pub(super) fn children(data: &[u8], base: usize) -> Children<'_> {
    Children { data, base, at: 0, count: 0, failed: false }
}

impl<'a> Iterator for Children<'a> {
    type Item = Result<BoxRef<'a>, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.at >= self.data.len() {
            return None;
        }
        self.count += 1;
        if self.count > MAX_CHILDREN {
            self.failed = true;
            return Some(Err(ReadError::invalid("box", "more boxes in one level than the reader walks")));
        }
        let rest = self.data.get(self.at..)?;
        match parse_box(rest, self.base.saturating_add(self.at)) {
            Ok(found) => {
                self.at = self.at.saturating_add(found.end.saturating_sub(found.start));
                Some(Ok(found))
            }
            Err(error) => {
                self.failed = true;
                Some(Err(error))
            }
        }
    }
}

/// The first child of type `kind`, or `None` (a malformed level before it
/// counts as none).
pub(super) fn find<'a>(data: &'a [u8], base: usize, kind: &[u8; 4]) -> Option<BoxRef<'a>> {
    children(data, base).map_while(Result::ok).find(|b| &b.kind == kind)
}
