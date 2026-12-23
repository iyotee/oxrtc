//! What a stream holds in memory, by owner (F21D2, D152): the profiler's heap
//! profile reads it to say which budget holds the bytes. Counts only, taken
//! under the locks the hot paths already take for a moment each, never a
//! copy of a frame.

use crate::Stream;
use crate::stream::Source;

/// Bytes and things held by one owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Holding {
    /// Bytes.
    pub bytes: u64,
    /// Frames.
    pub items: u64,
}

impl Holding {
    pub(crate) fn of(bytes: usize, items: usize) -> Self {
        Self { bytes: u64::try_from(bytes).unwrap_or(u64::MAX), items: u64::try_from(items).unwrap_or(u64::MAX) }
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.items = self.items.saturating_add(other.items);
    }
}

/// What one stream holds: the group of pictures its sources keep for a
/// newcomer, and what its consumers' queues have waiting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamMemory {
    /// The stream's name.
    pub name: String,
    /// The cached group of pictures of every source (the streams derived
    /// from it included).
    pub gop: Holding,
    /// The frames waiting in the consumers' queues.
    pub queues: Holding,
    /// Consumers whose queue is counted in `queues`.
    pub readers: u64,
}

impl Stream {
    /// What this stream holds now, derived streams included.
    pub fn memory(&self) -> StreamMemory {
        let mut held = StreamMemory { name: self.name().to_owned(), ..StreamMemory::default() };
        for source in self.sources().iter() {
            if let Source::Slot(slot) = source {
                let (gop, queues, readers) = slot.channel.memory();
                held.gop.add(gop);
                held.queues.add(queues);
                held.readers = held.readers.saturating_add(readers);
            }
        }
        for derived in self.derived.all() {
            let inner = derived.memory();
            held.gop.add(inner.gop);
            held.queues.add(inner.queues);
            held.readers = held.readers.saturating_add(inner.readers);
        }
        held
    }
}

impl crate::Hub {
    /// What every stream holds, in the hub's order.
    pub fn memory(&self) -> Vec<StreamMemory> {
        self.streams().iter().map(|stream| stream.memory()).collect::<Vec<_>>()
    }
}
