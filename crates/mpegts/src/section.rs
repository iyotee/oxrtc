//! Sections (ISO/IEC 13818-1, 2.4.4.1): put back together from the packets
//! of a PSI PID, their length bounded, their CRC checked, and read as long
//! sections.

use crate::crc::crc32;
use crate::events::Counters;

/// A long section's header and body.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Long<'a> {
    pub table_id: u8,
    /// `table_id_extension` (the program number of a PMT).
    pub extension: u16,
    pub version: u8,
    /// `current_next_indicator`.
    pub current: bool,
    pub number: u8,
    pub body: &'a [u8],
}

/// A whole section, its CRC already checked, as a long section.
pub(crate) fn long(whole: &[u8]) -> Option<Long<'_>> {
    let [table_id, _, _, e0, e1, version, number, _, rest @ ..] = whole else { return None };
    let body = rest.get(..rest.len().checked_sub(4)?)?;
    Some(Long {
        table_id: *table_id,
        extension: u16::from_be_bytes([*e0, *e1]),
        version: (version >> 1) & 0x1F,
        current: version & 1 != 0,
        number: *number,
        body,
    })
}

/// The packets of one PSI PID put back together.
#[derive(Debug, Default)]
pub(crate) struct SectionAsm {
    buf: Vec<u8>,
    /// The section's whole length once its header is in; 0 before.
    want: usize,
}

impl SectionAsm {
    /// Bytes held.
    pub(crate) fn len(&self) -> usize {
        self.buf.len()
    }

    /// Gives up the section in progress.
    pub(crate) fn reset(&mut self) {
        self.buf.clear();
        self.want = 0;
    }

    fn is_open(&self) -> bool {
        !self.buf.is_empty()
    }

    /// Takes bytes of the section in progress (or the start of one) from
    /// `data`; the number of bytes used. A section that is whole is pushed to
    /// `out` when its CRC holds.
    fn absorb(&mut self, data: &[u8], max: usize, out: &mut Vec<Vec<u8>>, counters: &mut Counters) -> usize {
        let mut used = 0;
        loop {
            let rest = data.get(used..).unwrap_or_default();
            if rest.is_empty() {
                return used;
            }
            let need = if self.want == 0 { 3 - self.buf.len() } else { self.want - self.buf.len() };
            let take = need.min(rest.len());
            self.buf.extend_from_slice(rest.get(..take).unwrap_or_default());
            used += take;
            if self.want == 0 {
                if self.buf.len() < 3 {
                    return used;
                }
                let (syntax, length) = match self.buf.get(1..3) {
                    Some(&[a, b]) => (a & 0x80 != 0, (usize::from(a & 0x0F) << 8) | usize::from(b)),
                    _ => (false, 0),
                };
                let want = 3 + length;
                if !syntax || want < 12 {
                    counters.bad_sections += 1;
                    self.reset();
                    return data.len();
                }
                if want > max {
                    counters.oversize_sections += 1;
                    self.reset();
                    return data.len();
                }
                self.want = want;
                continue;
            }
            if self.buf.len() == self.want {
                let whole = std::mem::take(&mut self.buf);
                self.reset();
                if crc32(&whole) == 0 {
                    counters.sections += 1;
                    out.push(whole);
                } else {
                    counters.crc_errors += 1;
                }
            }
            return used;
        }
    }

    /// A packet's payload: the pointer field and the end of the section in
    /// progress, then the sections that start in it; or, without
    /// `start`, more of the section in progress.
    pub(crate) fn push(
        &mut self,
        payload: &[u8],
        start: bool,
        max: usize,
        out: &mut Vec<Vec<u8>>,
        counters: &mut Counters,
    ) {
        if !start {
            if self.is_open() {
                self.absorb(payload, max, out, counters);
            }
            return;
        }
        let Some((&pointer, rest)) = payload.split_first() else {
            self.reset();
            return;
        };
        let Some((tail, mut fresh)) = rest.split_at_checked(usize::from(pointer)) else {
            counters.bad_sections += 1;
            self.reset();
            return;
        };
        if self.is_open() {
            self.absorb(tail, max, out, counters);
            if self.is_open() {
                // What the pointer said ended it did not: it is lost.
                counters.bad_sections += 1;
                self.reset();
            }
        }
        while let Some(&first) = fresh.first() {
            // Stuffing is 0xFF; go2rtc fills with 0x00, which no section
            // starts with (its table_id would be a PAT with no syntax
            // indicator), so an all-zero rest is stuffing and not a bad section.
            if first == 0xFF || fresh.iter().all(|b| *b == 0) {
                break;
            }
            let used = self.absorb(fresh, max, out, counters);
            fresh = fresh.get(used..).unwrap_or_default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(table_id: u8, ext: u16, version: u8, body: &[u8]) -> Vec<u8> {
        let length = 5 + body.len() + 4;
        let mut s = vec![table_id, 0xB0 | (length >> 8) as u8, length as u8];
        s.extend_from_slice(&ext.to_be_bytes());
        s.extend_from_slice(&[0xC1 | (version << 1), 0, 0]);
        s.extend_from_slice(body);
        let crc = crc32(&s);
        s.extend_from_slice(&crc.to_be_bytes());
        s
    }

    fn run(packets: &[(&[u8], bool)]) -> (Vec<Vec<u8>>, Counters, usize) {
        let mut asm = SectionAsm::default();
        let mut out = Vec::new();
        let mut c = Counters::default();
        for (payload, start) in packets {
            asm.push(payload, *start, 4096, &mut out, &mut c);
        }
        (out, c, asm.len())
    }

    #[test]
    fn a_section_in_one_packet_and_stuffing_after() {
        let s = make(2, 1, 3, &[9; 20]);
        let mut p = vec![0];
        p.extend_from_slice(&s);
        p.resize(184, 0xFF);
        let (out, c, held) = run(&[(&p, true)]);
        assert_eq!(out, vec![s.clone()]);
        assert_eq!((c.sections, held), (1, 0));
        let l = long(&s).unwrap();
        assert_eq!((l.table_id, l.extension, l.version, l.current, l.number), (2, 1, 3, true, 0));
        assert_eq!(l.body, &[9; 20][..]);
    }

    #[test]
    fn a_section_across_packets_and_two_in_one_packet() {
        let s = make(2, 1, 0, &[7; 300]);
        let (a, b) = s.split_at(150);
        let mut p1 = vec![0];
        p1.extend_from_slice(a);
        let (out, _, held) = run(&[(&p1, true), (b, false)]);
        assert_eq!(out, vec![s.clone()]);
        assert_eq!(held, 0);
        // The end of one and the start of the next, behind a pointer field.
        let t = make(0, 1, 0, &[1, 2, 3, 4]);
        let mut p2 = vec![b.len() as u8];
        p2.extend_from_slice(b);
        p2.extend_from_slice(&t);
        let (out, _, _) = run(&[(&p1, true), (&p2, true)]);
        assert_eq!(out, vec![s, t]);
    }

    #[test]
    fn zero_stuffing_after_a_section_is_stuffing_as_go2rtc_writes_it() {
        // The first packet of go2rtc 1.9.15's GET /api/stream.ts: its PAT, then zeros.
        let pat =
            [0x00, 0x00, 0xB0, 0x0D, 0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01, 0xF0, 0x00, 0x2A, 0xB1, 0x04, 0xB2];
        let mut p = pat.to_vec();
        p.resize(184, 0x00);
        let (out, c, held) = run(&[(&p, true)]);
        assert_eq!(out.len(), 1);
        assert_eq!((c.sections, c.bad_sections, held), (1, 0, 0), "{c:?}");
        // A zero that begins something else than stuffing is still read as a table.
        let mut q = pat.to_vec();
        q.extend_from_slice(&[0, 0, 0, 7]);
        q.resize(184, 0xFF);
        let (_, c, _) = run(&[(&q, true)]);
        assert_eq!(c.bad_sections, 1);
    }

    #[test]
    fn a_bad_crc_a_bad_length_and_a_lost_end_are_counted() {
        let mut s = make(2, 1, 0, &[1; 10]);
        let last = s.len() - 1;
        s[last] ^= 1;
        let mut p = vec![0];
        p.extend_from_slice(&s);
        let (out, c, _) = run(&[(&p, true)]);
        assert!(out.is_empty());
        assert_eq!(c.crc_errors, 1);
        let (out, c, _) = run(&[(&[0, 2, 0x30, 0x02, 0, 0, 0], true)]);
        assert!(out.is_empty() && c.bad_sections == 1, "no syntax indicator");
        let (_, c, _) = run(&[(&[0, 2, 0xBF, 0xFF, 0, 0, 0], true)]);
        assert_eq!(c.oversize_sections, 1, "a section longer than the bound");
    }

    #[test]
    fn a_pointer_past_the_packet_and_a_continuation_without_a_start() {
        let (out, c, held) = run(&[(&[200, 1, 2], true), (&[1, 2, 3], false)]);
        assert!(out.is_empty());
        assert_eq!((c.bad_sections, held), (1, 0));
    }

    #[test]
    fn the_section_in_progress_is_bounded() {
        let s = make(2, 1, 0, &[5; 3000]);
        let mut asm = SectionAsm::default();
        let mut out = Vec::new();
        let mut c = Counters::default();
        let mut first = vec![0];
        first.extend_from_slice(&s[..183]);
        asm.push(&first, true, 1000, &mut out, &mut c);
        assert_eq!((c.oversize_sections, asm.len()), (1, 0), "refused at its header");
    }
}
