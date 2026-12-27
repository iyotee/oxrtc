//! The NAL units of a byte stream in Annex B (ITU-T H.264 and H.265, annex B):
//! start codes `00 00 01`, a zero before one making it four bytes, zeros after
//! a unit ahead of the next code. Fed in pieces of any size, it gives the same
//! units whatever the cut, holds only the unit that is open, and refuses to
//! hold more than a bound.

/// The bytes of a unit's head the scanner keeps for one it throws away.
pub(crate) const HEAD: usize = 3;

/// What the scanner finds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Scan<'a> {
    /// A whole NAL unit: its header and payload, without start code or
    /// trailing zeros.
    Nal(&'a [u8]),
    /// Bytes before the first start code, thrown away.
    Skipped(usize),
    /// The open unit grew past the bound: it is thrown away up to the next
    /// start code. Carries its size at that point and its first bytes, so that
    /// the reader can tell what it was (the same whatever the cut).
    Oversized(usize, [u8; HEAD]),
}

/// A stream of NAL units cut at its start codes.
#[derive(Debug)]
pub(crate) struct NalScanner {
    /// The bytes since `head`: the open unit, whose start code is gone.
    buf: Vec<u8>,
    /// The first unconsumed byte of `buf`.
    head: usize,
    /// Where to look for the next start code, from `head`.
    scan: usize,
    /// A start code was seen: `buf` holds a unit.
    open: bool,
    /// The open unit is being thrown away.
    discarding: bool,
    /// Zero bytes at the end of the bytes thrown away before the first start
    /// code: leading zeros that belong to it, not garbage, unless more garbage
    /// follows.
    lead_zeros: usize,
    /// Garbage bytes before the first start code, in all.
    lead_total: usize,
    /// How many of them were told.
    told: usize,
    /// The most a unit may hold.
    max_nal: usize,
}

/// One move of the scanner.
enum Step {
    Again,
    Done,
    Skipped(usize),
    Oversized(usize, [u8; HEAD]),
    Unit(usize, usize),
}

impl NalScanner {
    /// A scanner that refuses a unit over `max_nal` bytes.
    pub fn new(max_nal: usize) -> Self {
        Self {
            buf: Vec::new(),
            head: 0,
            scan: 0,
            open: false,
            discarding: false,
            lead_zeros: 0,
            lead_total: 0,
            told: 0,
            max_nal: max_nal.max(1),
        }
    }

    /// Bytes held (the open unit).
    pub fn held(&self) -> usize {
        self.buf.len().saturating_sub(self.head)
    }

    /// Bytes read before the first start code so far.
    pub fn lead_total(&self) -> usize {
        self.lead_total
    }

    /// The first `n` bytes of the unit being read, when they are in: enough
    /// to tell what the unit is before its end is found.
    pub fn peek(&self, n: usize) -> Option<&[u8]> {
        if !self.open {
            return None;
        }
        self.buf.get(self.head..self.head.checked_add(n)?)
    }

    /// Takes the next bytes. Call [`next`](Self::next) until it answers `None`
    /// before feeding again.
    pub fn feed(&mut self, data: &[u8]) {
        if self.head > 0 {
            self.buf.drain(..self.head);
            self.head = 0;
        }
        self.buf.extend_from_slice(data);
    }

    /// The next thing the bytes fed so far make, or `None` when they make no
    /// more until others come.
    pub fn next(&mut self) -> Option<Scan<'_>> {
        loop {
            match self.step() {
                Step::Again => {}
                Step::Done => return None,
                Step::Skipped(n) => return Some(Scan::Skipped(n)),
                Step::Oversized(n, head) => return Some(Scan::Oversized(n, head)),
                Step::Unit(from, end) => {
                    return Some(Scan::Nal(trim_zeros(self.buf.get(from..end).unwrap_or_default())));
                }
            }
        }
    }

    fn step(&mut self) -> Step {
        let rest = self.buf.get(self.head..).unwrap_or_default();
        let Some(at) = find_start_code(rest, self.scan) else {
            return self.no_start_code();
        };
        let from = self.head;
        let end = from + at;
        let lead_bytes = rest.get(..at).unwrap_or_default();
        self.head = end + 3;
        self.scan = 0;
        if self.discarding {
            self.discarding = false;
            self.open = true;
            return Step::Again;
        }
        if !self.open {
            // The first start code: what came before it is not a unit.
            self.open = true;
            let total = account(lead_bytes, &mut self.lead_zeros);
            self.lead_zeros = 0;
            self.lead_total = self.lead_total.saturating_add(total);
            let told = self.lead_total.saturating_sub(self.told);
            self.told = self.lead_total;
            return if told > 0 { Step::Skipped(told) } else { Step::Again };
        }
        if trim_zeros(self.buf.get(from..end).unwrap_or_default()).is_empty() {
            return Step::Again;
        }
        if end - from > self.max_nal {
            return Step::Oversized(end - from, self.head_at(from));
        }
        Step::Unit(from, end)
    }

    /// The first bytes of the unit that starts at `from`.
    fn head_at(&self, from: usize) -> [u8; HEAD] {
        let mut head = [0; HEAD];
        for (slot, byte) in head.iter_mut().zip(self.buf.get(from..).unwrap_or_default()) {
            *slot = *byte;
        }
        head
    }

    /// The bytes since `head` hold no start code.
    fn no_start_code(&mut self) -> Step {
        let held = self.buf.len().saturating_sub(self.head);
        self.scan = held.saturating_sub(2);
        if !self.open && !self.discarding {
            // Before the first start code only the last two bytes can still
            // become one.
            let drop = held.saturating_sub(2);
            let region = self.buf.get(self.head..self.head + drop).unwrap_or_default();
            let total = account(region, &mut self.lead_zeros);
            self.lead_total = self.lead_total.saturating_add(total);
            self.head += drop;
            self.scan = 0;
            return Step::Done;
        }
        if self.discarding {
            let drop = held.saturating_sub(2);
            self.head += drop;
            self.scan = 0;
            return Step::Done;
        }
        if held > self.max_nal {
            // A unit too long: dropped, keeping the two bytes a start code
            // could still straddle.
            let head = self.head_at(self.head);
            self.head += held - 2;
            self.scan = 0;
            self.open = false;
            self.discarding = true;
            return Step::Oversized(held, head);
        }
        Step::Done
    }

    /// The stream ended: the open unit, if it is whole enough to be one.
    pub fn finish(&mut self) -> Option<&[u8]> {
        if !self.open {
            return None;
        }
        self.open = false;
        let unit = trim_zeros(self.buf.get(self.head..).unwrap_or_default());
        self.scan = 0;
        (!unit.is_empty()).then_some(unit)
    }
}

/// Counts the garbage in `region` ahead of the first start code: every byte up
/// to the last one that is not zero, those before it included. Zeros at the
/// end wait in `pending`, since more garbage after them makes them garbage.
fn account(region: &[u8], pending: &mut usize) -> usize {
    let mut garbage = 0;
    for &byte in region {
        if byte == 0 {
            *pending += 1;
        } else {
            garbage += *pending + 1;
            *pending = 0;
        }
    }
    garbage
}

/// `data` without its trailing zero bytes.
fn trim_zeros(data: &[u8]) -> &[u8] {
    let end = data.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1);
    data.get(..end).unwrap_or_default()
}

/// The offset of the first `00 00 01` at or after `from`.
fn find_start_code(data: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while let Some(window) = data.get(i..i + 3) {
        // The third byte decides how far to jump: anything above 1 cannot be
        // part of a code, and a 1 needs the two before it zero.
        match window {
            [0, 0, 1] => return Some(i),
            [_, _, c] if *c > 1 => i += 3,
            [_, 0, 0] => i += 1,
            [_, b, _] if *b != 0 => i += 2,
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
#[path = "annexb_tests.rs"]
mod tests;
