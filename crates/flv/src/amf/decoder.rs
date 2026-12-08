//! What both formats' readers share: the cursor, the bounds, and the
//! reference tables of containers.
//!
//! A reference repeats a value, so it is charged as if the value had been
//! written again: its values against [`Limits::values`], its text against
//! [`Limits::expanded_bytes`], its height against [`Limits::depth`]. Without
//! that a few hundred bytes of references to references grow without end.

use super::Limits;
use super::cursor::Cursor;
use super::error::{AmfError, AmfErrorKind};
use super::value::AmfValue;

/// What a value read so far weighs.
#[derive(Clone, Copy, Default)]
pub(super) struct Weight {
    values: usize,
    bytes: usize,
    height: usize,
}

/// Where a container started, to weigh it when it ends.
pub(super) struct Open {
    values: usize,
    bytes: usize,
    deepest: usize,
    depth: usize,
}

/// The containers a later reference may name, in the order they started. An
/// entry is empty while its container is being read.
#[derive(Default)]
pub(super) struct Complex {
    entries: Vec<Option<(AmfValue, Weight)>>,
}

pub(super) struct Decoder<'a> {
    pub(super) cursor: Cursor<'a>,
    pub(super) limits: Limits,
    values: usize,
    bytes: usize,
    repeated: usize,
    /// The deepest value read since the innermost [`Open`].
    deepest: usize,
}

impl<'a> Decoder<'a> {
    pub(super) fn new(cursor: Cursor<'a>, limits: Limits) -> Self {
        Self { cursor, limits, values: 0, bytes: 0, repeated: 0, deepest: 0 }
    }

    pub(super) fn error(&self, kind: AmfErrorKind) -> AmfError {
        self.cursor.error(kind)
    }

    /// Counts one value at `depth`.
    pub(super) fn value_at(&mut self, depth: usize) -> Result<(), AmfError> {
        if depth > self.limits.depth {
            return Err(self.error(AmfErrorKind::TooDeep));
        }
        self.values += 1;
        if self.values > self.limits.values {
            return Err(self.error(AmfErrorKind::TooManyValues));
        }
        self.deepest = self.deepest.max(depth);
        Ok(())
    }

    /// `length` bytes of text, as the peer declared them, no more than `most`.
    pub(super) fn text(&mut self, length: usize, most: usize) -> Result<String, AmfError> {
        if length > self.cursor.left() {
            return Err(self.error(AmfErrorKind::Truncated));
        }
        if length > most {
            return Err(self.error(AmfErrorKind::StringTooLong));
        }
        let raw = self.cursor.take(length)?;
        self.bytes += raw.len();
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    /// A declared count of members, each at least `each` bytes long, checked
    /// before anything is allocated for them.
    pub(super) fn count(&mut self, declared: usize, each: usize) -> Result<usize, AmfError> {
        if declared > self.limits.members {
            return Err(self.error(AmfErrorKind::TooManyMembers));
        }
        if declared.saturating_mul(each) > self.cursor.left() {
            return Err(self.error(AmfErrorKind::Truncated));
        }
        Ok(declared)
    }

    /// Adds a member to a list that has none declared (an object, the named
    /// part of an array).
    pub(super) fn push<T>(&mut self, list: &mut Vec<T>, member: T) -> Result<(), AmfError> {
        if list.len() >= self.limits.members {
            return Err(self.error(AmfErrorKind::TooManyMembers));
        }
        list.push(member);
        Ok(())
    }

    /// Charges text a reference repeats.
    pub(super) fn repeat_bytes(&mut self, bytes: usize) -> Result<(), AmfError> {
        self.repeated = self.repeated.saturating_add(bytes);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.repeated > self.limits.expanded_bytes {
            return Err(self.error(AmfErrorKind::TooMuchRepeated));
        }
        Ok(())
    }

    /// Starts a container at `depth` and gives it its place in `table`.
    pub(super) fn open(&mut self, table: &mut Complex, depth: usize) -> Result<(usize, Open), AmfError> {
        if table.entries.len() >= self.limits.references {
            return Err(self.error(AmfErrorKind::TooManyReferences));
        }
        table.entries.push(None);
        let open = Open { values: self.values, bytes: self.bytes, deepest: self.deepest, depth };
        self.deepest = depth;
        Ok((table.entries.len() - 1, open))
    }

    /// Ends a container: it can be referenced from now on.
    pub(super) fn close(&mut self, table: &mut Complex, (index, open): (usize, Open), value: AmfValue) -> AmfValue {
        let weight = Weight {
            // The container itself was counted just before it was opened.
            values: self.values - open.values + 1,
            bytes: self.bytes - open.bytes,
            height: self.deepest.saturating_sub(open.depth) + 1,
        };
        self.deepest = self.deepest.max(open.deepest);
        if let Some(entry) = table.entries.get_mut(index) {
            *entry = Some((value.clone(), weight));
        }
        value
    }

    /// The value a reference to `index` repeats, placed at `depth`.
    pub(super) fn repeat(&mut self, table: &Complex, index: usize, depth: usize) -> Result<AmfValue, AmfError> {
        let entry = table.entries.get(index).ok_or_else(|| self.error(AmfErrorKind::UnknownReference))?;
        let (value, weight) = entry.as_ref().ok_or_else(|| self.error(AmfErrorKind::CircularReference))?;
        let deepest = depth + weight.height - 1;
        if deepest > self.limits.depth {
            return Err(self.error(AmfErrorKind::TooDeep));
        }
        // The reference was counted as one value already.
        self.values = self.values.saturating_add(weight.values.saturating_sub(1));
        if self.values > self.limits.values {
            return Err(self.error(AmfErrorKind::TooManyValues));
        }
        self.repeat_bytes(weight.bytes)?;
        self.deepest = self.deepest.max(deepest);
        Ok(value.clone())
    }
}
