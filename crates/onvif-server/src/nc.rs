//! The nonce counts of one HTTP Digest nonce (F18 OVC3).

/// How far behind the highest `nc` of a nonce one may still arrive.
const NC_WINDOW: u32 = 64;

/// The `nc`s of one nonce already granted: the highest, and which of the
/// [`NC_WINDOW`] below it. The requests one client counts in order reach a
/// server in any order (several connections, several tasks), so the rule is
/// that none is taken twice, not that they rise.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Taken {
    highest: u32,
    /// Bit `i`: `highest - i` is taken.
    seen: u64,
}

impl Taken {
    /// Takes `nc` (1 or more) if nobody has; `false` for a replay, and for one
    /// too far behind to tell.
    pub(crate) fn take(&mut self, nc: u32) -> bool {
        if nc > self.highest {
            let step = nc - self.highest;
            self.seen = if step < NC_WINDOW { self.seen << step } else { 0 } | 1;
            self.highest = nc;
            return true;
        }
        let behind = self.highest - nc;
        if behind >= NC_WINDOW || self.seen & (1 << behind) != 0 {
            return false;
        }
        self.seen |= 1 << behind;
        true
    }

    pub(crate) fn unused(self) -> bool {
        self.highest == 0
    }

    /// No `nc` is taken from here on: a client that sends no `qop` uses its
    /// nonce once.
    pub(crate) fn spend(&mut self) {
        *self = Taken { highest: u32::MAX, seen: u64::MAX };
    }
}
