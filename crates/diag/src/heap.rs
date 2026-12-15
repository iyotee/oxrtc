//! The heap profile (F21D2, D152): not an allocator's sample but oxrtc's own
//! memory accounts. Every bound the server keeps has an owner (the output
//! memory budget, a stream's group-of-pictures cache, a consumer's queue,
//! the log ring, the stills cache), and each reports the bytes it holds; an
//! [`Account`]'s path is the owner chain (`api.output_memory;hls`,
//! `stream cam1;consumer 3 rtsp;queue`) that a flame graph draws, its value
//! the bytes held.
//!
//! A Go heap profile says which allocation site holds the memory; this one
//! says which *budget* does, which is the question an operator who tuned
//! `api.output_memory` or `api.gop_cache_mib` asks. Read with
//! `go tool pprof -top http://host/debug/pprof/heap`.

use crate::pprof::MAX_PATH_DEPTH;
use crate::proto::{Frames, Strings, Tail, finish, value_type, write_sample};

/// Most accounts one profile carries: a server with that many streams and
/// readers is long past what a table is read for, and the rest is counted
/// in [`Heap::dropped`].
pub const MAX_ACCOUNTS: usize = 4096;

/// What one owner holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The owner chain, outermost first.
    pub path: Vec<String>,
    /// Bytes held.
    pub bytes: u64,
    /// Things held (frames, segments, sessions...): `inuse_objects`.
    pub items: u64,
}

/// The accounts of one reading, bounded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heap {
    accounts: Vec<Account>,
    dropped: u64,
}

impl Heap {
    /// Adds one account; one past [`MAX_ACCOUNTS`], or one that holds
    /// nothing, is left out (counted when it was refused for room).
    pub fn add(&mut self, path: &[&str], bytes: u64, items: u64) {
        if bytes == 0 && items == 0 {
            return;
        }
        if self.accounts.len() >= MAX_ACCOUNTS {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.accounts.push(Account { path: path.iter().map(|s| (*s).to_owned()).collect(), bytes, items });
    }

    /// The accounts, the heaviest first, ties in path order.
    pub fn sorted(&self) -> Vec<&Account> {
        let mut sorted: Vec<&Account> = self.accounts.iter().collect();
        sorted.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
        sorted
    }

    /// Accounts refused for room.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Bytes held across every account.
    pub fn total_bytes(&self) -> u64 {
        self.accounts.iter().fold(0u64, |sum, a| sum.saturating_add(a.bytes))
    }

    /// How many accounts.
    pub fn len(&self) -> usize {
        self.accounts.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    /// The profile as pprof's `Profile`: `inuse_space`/`bytes` (the default
    /// sample type, as `go tool pprof -top` of a Go heap shows) and
    /// `inuse_objects`/`count`; one sample per account, its stack the owner
    /// chain leaf first.
    pub fn encode(&self, time_nanos: i64) -> Vec<u8> {
        let mut strings = Strings::new();
        let space = value_type(&mut strings, "inuse_space", "bytes");
        let objects = value_type(&mut strings, "inuse_objects", "count");
        let default_index = strings.intern("inuse_space");
        let mut frames = Frames::new();
        let mut samples = Vec::new();
        for account in self.sorted() {
            let depth = account.path.len().min(MAX_PATH_DEPTH);
            let owners = account.path.get(..depth).unwrap_or(&account.path);
            let ids: Vec<u64> = owners.iter().rev().map(|name| frames.id_of(name, &mut strings)).collect();
            let signed = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
            write_sample(&mut samples, &ids, &[signed(account.bytes), signed(account.items)]);
        }
        finish(&Tail {
            sample_types: &[space.clone(), objects],
            samples: &samples,
            frames: &frames,
            strings: &strings,
            time_nanos,
            duration_nanos: 0,
            period_type: &space,
            period: 1,
            default_sample_type: default_index,
        })
    }

    /// The accounts as a table (`?debug=1`): bytes, items, owner chain with
    /// `;` between the owners, the heaviest first, a total and what was
    /// left out.
    pub fn render(&self) -> String {
        let mut out = String::from("heap profile: inuse_space from oxrtc's memory accounts\n");
        out.push_str(&format!("{:>14}  {:>10}  owner\n", "bytes", "items"));
        for account in self.sorted() {
            out.push_str(&format!("{:>14}  {:>10}  {}\n", account.bytes, account.items, account.path.join(";")));
        }
        out.push_str(&format!("{:>14}  {:>10}  total ({} accounts)\n", self.total_bytes(), "", self.len()));
        if self.dropped > 0 {
            out.push_str(&format!("# {} more accounts were left out (limit {MAX_ACCOUNTS})\n", self.dropped));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;
    use crate::wire::{check_profile, packed, read_fields};

    fn sample() -> Heap {
        let mut heap = Heap::default();
        heap.add(&["api.output_memory", "hls"], 5_000, 3);
        heap.add(&["stream cam1", "gop cache"], 90_000, 120);
        heap.add(&["stream cam1", "consumer 3 rtsp", "queue"], 700, 4);
        heap.add(&["nothing"], 0, 0);
        heap
    }

    #[test]
    fn an_account_that_holds_nothing_is_not_kept_and_the_heaviest_comes_first() {
        let heap = sample();
        assert_eq!(heap.len(), 3);
        assert_eq!(heap.total_bytes(), 95_700);
        let sorted = heap.sorted();
        assert_eq!(sorted[0].path, ["stream cam1", "gop cache"]);
        assert_eq!(sorted[2].bytes, 700);
    }

    #[test]
    fn the_profile_is_structurally_valid_and_carries_bytes_then_items() {
        let bytes = sample().encode(1_700_000_000_000_000_000);
        let summary = check_profile(&bytes).expect("a structurally valid profile");
        assert_eq!(summary.samples, 3);
        let fields = read_fields(&bytes).unwrap();
        let first = fields.iter().find(|f| f.number == 2).unwrap();
        let inner = read_fields(first.bytes).unwrap();
        let values = packed(inner.iter().find(|f| f.number == 2).unwrap().bytes).unwrap();
        assert_eq!(values, [90_000, 120], "the heaviest account first: bytes, then items");
        let strings: Vec<String> =
            fields.iter().filter(|f| f.number == 6).map(|f| String::from_utf8_lossy(f.bytes).into_owned()).collect();
        for name in ["inuse_space", "inuse_objects", "bytes", "stream cam1", "gop cache", "consumer 3 rtsp"] {
            assert!(strings.iter().any(|s| s == name), "{name} is in the string table: {strings:?}");
        }
    }

    #[test]
    fn a_sample_stack_is_the_owner_chain_leaf_first() {
        let mut heap = Heap::default();
        heap.add(&["root", "middle", "leaf"], 10, 1);
        let bytes = heap.encode(0);
        let fields = read_fields(&bytes).unwrap();
        let sample = read_fields(fields.iter().find(|f| f.number == 2).unwrap().bytes).unwrap();
        let ids = packed(sample.iter().find(|f| f.number == 1).unwrap().bytes).unwrap();
        // Frames are numbered in the order the leaf-first walk meets them.
        assert_eq!(ids, [1, 2, 3]);
        let names: Vec<String> =
            fields.iter().filter(|f| f.number == 6).map(|f| String::from_utf8_lossy(f.bytes).into_owned()).collect();
        let functions: Vec<Vec<u64>> = fields
            .iter()
            .filter(|f| f.number == 5)
            .map(|f| read_fields(f.bytes).unwrap().iter().map(|g| g.varint).collect())
            .collect();
        let leaf_name = &names[usize::try_from(functions[0][1]).unwrap()];
        assert_eq!(leaf_name, "leaf", "the first location of a sample is its leaf");
    }

    #[test]
    fn the_text_lists_every_owner_with_a_total() {
        let text = sample().render();
        assert!(text.contains("stream cam1;gop cache"), "{text}");
        assert!(text.contains("95700"), "the total: {text}");
        let heavy = text.find("gop cache").unwrap();
        let light = text.find("consumer 3 rtsp").unwrap();
        assert!(heavy < light, "heaviest first: {text}");
    }

    #[test]
    fn more_accounts_than_the_limit_are_counted_not_kept() {
        let mut heap = Heap::default();
        for i in 0..MAX_ACCOUNTS + 5 {
            heap.add(&["owner"], u64::try_from(i + 1).unwrap(), 1);
        }
        assert_eq!(heap.len(), MAX_ACCOUNTS);
        assert_eq!(heap.dropped(), 5);
        assert!(heap.render().contains("5 more accounts"));
    }

    #[test]
    fn a_path_deeper_than_the_limit_is_cut_not_unbounded() {
        let mut heap = Heap::default();
        let names: Vec<String> = (0..MAX_PATH_DEPTH + 40).map(|i| format!("n{i}")).collect();
        let path: Vec<&str> = names.iter().map(String::as_str).collect();
        heap.add(&path, 1, 1);
        let summary = check_profile(&heap.encode(0)).unwrap();
        assert_eq!(summary.locations, MAX_PATH_DEPTH);
    }

    #[test]
    fn an_empty_heap_is_a_valid_profile() {
        assert_eq!(check_profile(&Heap::default().encode(0)).unwrap().samples, 0);
    }
}
