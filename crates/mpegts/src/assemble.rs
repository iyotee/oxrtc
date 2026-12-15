//! A PES put back together from the payloads of one PID's packets
//! (ISO/IEC 13818-1, 2.4.3.6 and 2.4.3.7), and read.

use bytes::Bytes;

use crate::events::PesPacket;

/// Capacity kept ready for the next PES, at most.
const HINT_CAP: usize = 256 * 1024;

/// Why a PES was not given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Its start code or its header is not one.
    Bad,
    /// It ended before the length it declared.
    Truncated,
}

/// A PES taken from an assembly.
#[derive(Debug)]
pub(crate) enum Closed {
    Nothing,
    Pes(PesPacket),
    Dropped(Fault),
}

/// One PID's PES in progress.
#[derive(Debug, Default)]
pub(crate) struct Assembly {
    buf: Vec<u8>,
    open: bool,
    /// The whole PES's length, header included, when the packet length says one.
    declared: Option<usize>,
    checked: bool,
    pcr: Option<u64>,
    random_access: bool,
    hint: usize,
}

/// `stream_id`s that have no optional header.
fn bare(stream_id: u8) -> bool {
    matches!(stream_id, 0xBC | 0xBE | 0xBF | 0xF0 | 0xF1 | 0xF2 | 0xF8 | 0xFF)
}

/// A 33-bit time from its five bytes, or `None` when a marker bit is clear.
fn time(b: &[u8]) -> Option<u64> {
    let &[a, b1, c, d, e] = b.first_chunk::<5>()?;
    if a & 1 == 0 || c & 1 == 0 || e & 1 == 0 {
        return None;
    }
    Some(
        (u64::from(a & 0x0E) << 29)
            | (u64::from(b1) << 22)
            | (u64::from(c >> 1) << 15)
            | (u64::from(d) << 7)
            | u64::from(e >> 1),
    )
}

/// A PES from the bytes put back together: `None` when its header is not one.
/// `bad_times` is set when its times were unreadable.
fn parse(pid: u16, buf: Vec<u8>, pcr: Option<u64>, random_access: bool, bad_times: &mut bool) -> Option<PesPacket> {
    let &[0, 0, 1, stream_id, l0, l1] = buf.first_chunk::<6>()? else { return None };
    let declared = usize::from(u16::from_be_bytes([l0, l1]));
    let end = if declared == 0 { buf.len() } else { (6 + declared).min(buf.len()) };
    let (mut pts, mut dts, start) = (None, None, 6);
    let start = if bare(stream_id) {
        start
    } else {
        let &[marker, flags, length] = buf.get(6..9)?.first_chunk::<3>()?;
        if marker & 0xC0 != 0x80 {
            return None;
        }
        let start = 9 + usize::from(length);
        let fields = buf.get(9..start.min(end))?;
        if start > end {
            return None;
        }
        match flags >> 6 {
            2 => pts = time(fields),
            3 => {
                pts = time(fields);
                dts = time(fields.get(5..).unwrap_or_default());
                if dts.is_none() {
                    pts = None;
                }
            }
            _ => {}
        }
        if flags >> 6 >= 2 && pts.is_none() {
            *bad_times = true;
        }
        start
    };
    let mut data = Bytes::from(buf);
    data.truncate(end);
    if start > data.len() {
        return None;
    }
    let data = data.split_off(start);
    Some(PesPacket { pid, stream_id, pts, dts, pcr, random_access, data })
}

impl Assembly {
    /// Bytes held.
    pub(crate) fn len(&self) -> usize {
        self.buf.len()
    }

    /// Whether a PES is in progress.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Gives up the PES in progress.
    pub(crate) fn clear(&mut self) {
        self.buf.clear();
        self.open = false;
        self.declared = None;
        self.checked = false;
    }

    /// Whether the PES in progress has all the bytes it declared.
    pub(crate) fn is_complete(&self) -> bool {
        self.open && self.declared.is_some_and(|d| self.buf.len() >= d)
    }

    fn check(&mut self) -> Result<(), Fault> {
        if self.checked {
            return Ok(());
        }
        if let Some(code) = self.buf.get(..3)
            && code != [0, 0, 1]
        {
            self.clear();
            return Err(Fault::Bad);
        }
        if let Some(&[_, _, _, _, l0, l1]) = self.buf.first_chunk::<6>() {
            let length = usize::from(u16::from_be_bytes([l0, l1]));
            self.declared = (length != 0).then_some(6 + length);
            self.checked = true;
        }
        Ok(())
    }

    /// Starts a PES with the first packet's payload (what closes the one
    /// before is the caller's).
    pub(crate) fn start(&mut self, payload: &[u8], pcr: Option<u64>, random_access: bool) -> Result<(), Fault> {
        self.clear();
        self.buf.reserve(self.hint.max(payload.len()).min(HINT_CAP));
        self.buf.extend_from_slice(payload);
        self.open = true;
        self.pcr = pcr;
        self.random_access = random_access;
        self.check()
    }

    /// Adds a packet's payload.
    pub(crate) fn append(&mut self, payload: &[u8]) -> Result<(), Fault> {
        self.buf.extend_from_slice(payload);
        self.check()
    }

    /// Takes the PES in progress as it is.
    pub(crate) fn close(&mut self, pid: u16, bad_times: &mut bool) -> Closed {
        if !self.open {
            return Closed::Nothing;
        }
        if self.declared.is_some_and(|d| self.buf.len() < d) {
            self.clear();
            return Closed::Dropped(Fault::Truncated);
        }
        let buf = std::mem::take(&mut self.buf);
        self.hint = buf.len();
        self.clear();
        match parse(pid, buf, self.pcr, self.random_access, bad_times) {
            Some(pes) => Closed::Pes(pes),
            None => Closed::Dropped(Fault::Bad),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pes(stream_id: u8, declared: u16, flags: u8, fields: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, stream_id];
        out.extend_from_slice(&declared.to_be_bytes());
        out.extend_from_slice(&[0x80, flags, fields.len() as u8]);
        out.extend_from_slice(fields);
        out.extend_from_slice(payload);
        out
    }

    fn stamp(prefix: u8, t: u64) -> [u8; 5] {
        [
            (prefix << 4) | (((t >> 30) & 7) as u8) << 1 | 1,
            (t >> 22) as u8,
            ((t >> 14) & 0xFE) as u8 | 1,
            (t >> 7) as u8,
            ((t << 1) & 0xFE) as u8 | 1,
        ]
    }

    fn close(bytes: Vec<u8>) -> (Closed, bool) {
        let mut a = Assembly::default();
        let _ = a.start(&bytes, Some(27), true);
        let mut bad = false;
        (a.close(0x100, &mut bad), bad)
    }

    #[test]
    fn times_are_read_raw_with_their_markers() {
        let t = 0x1_FFFF_FFFFu64;
        let mut fields = stamp(3, t).to_vec();
        fields.extend_from_slice(&stamp(1, 12345));
        let (Closed::Pes(p), _) = close(pes(0xE0, 0, 0xC0, &fields, b"abc")) else { panic!() };
        assert_eq!((p.pts, p.dts, p.pcr, p.random_access), (Some(t), Some(12345), Some(27), true));
        assert_eq!((p.stream_id, &p.data[..]), (0xE0, &b"abc"[..]));
        let (Closed::Pes(p), _) = close(pes(0xC0, 0, 0x80, &stamp(2, 9), b"x")) else { panic!() };
        assert_eq!((p.pts, p.dts), (Some(9), None));
    }

    #[test]
    fn a_header_field_is_skipped_by_its_length() {
        let mut fields = stamp(2, 90).to_vec();
        fields.extend_from_slice(&[0xAA; 7]);
        let (Closed::Pes(p), _) = close(pes(0xE0, 0, 0x80, &fields, b"data")) else { panic!() };
        assert_eq!((p.pts, &p.data[..]), (Some(90), &b"data"[..]));
        let (Closed::Pes(p), _) = close(pes(0xE0, 0, 0x00, &[1, 2, 3], b"data")) else { panic!() };
        assert_eq!((p.pts, &p.data[..]), (None, &b"data"[..]));
    }

    #[test]
    fn a_marker_bit_clear_loses_the_time_not_the_data() {
        let mut fields = stamp(2, 90);
        fields[4] &= !1;
        let (Closed::Pes(p), bad) = close(pes(0xE0, 0, 0x80, &fields, b"data")) else { panic!() };
        assert!(bad && p.pts.is_none());
        assert_eq!(&p.data[..], b"data");
    }

    #[test]
    fn times_flagged_and_not_written_are_a_bad_time() {
        let (Closed::Pes(p), bad) = close(pes(0xE0, 0, 0x80, &[], b"x")) else { panic!() };
        assert!(bad && p.pts.is_none() && &p.data[..] == b"x");
    }

    #[test]
    fn bare_streams_have_no_optional_header() {
        let mut b = vec![0, 0, 1, 0xBE, 0, 3];
        b.extend_from_slice(&[0xFF; 3]);
        let (Closed::Pes(p), _) = close(b) else { panic!() };
        assert_eq!((p.stream_id, p.data.len(), p.pts), (0xBE, 3, None));
    }

    #[test]
    fn a_declared_length_closes_the_pes_and_cuts_what_follows_it() {
        let mut a = Assembly::default();
        let p = pes(0xC0, 3 + 4, 0x00, &[], b"abcd");
        assert!(a.start(&p[..10], None, false).is_ok());
        assert!(!a.is_complete());
        let mut longer = p[10..].to_vec();
        longer.extend_from_slice(&[0xFF; 5]);
        assert!(a.append(&longer).is_ok());
        assert!(a.is_complete());
        let mut bad = false;
        let Closed::Pes(got) = a.close(1, &mut bad) else { panic!() };
        assert_eq!(&got.data[..], b"abcd");
    }

    #[test]
    fn what_ends_before_its_length_or_is_not_a_pes_is_dropped() {
        let p = pes(0xC0, 100, 0x00, &[], b"abcd");
        assert!(matches!(close(p).0, Closed::Dropped(Fault::Truncated)));
        let mut a = Assembly::default();
        assert_eq!(a.start(&[0, 0, 2, 0xE0, 0, 0, 0x80, 0, 0], None, false), Err(Fault::Bad));
        assert!(matches!(close(vec![0, 0, 1]).0, Closed::Dropped(Fault::Bad)));
        let mut a = Assembly::default();
        assert_eq!(a.start(&[0, 1], None, false), Ok(()));
        assert_eq!(a.append(&[1, 0xE0]), Err(Fault::Bad), "refused as soon as the start code is wrong");
        assert!(!a.is_open() && a.len() == 0);
    }

    #[test]
    fn a_header_longer_than_the_pes_is_dropped() {
        let p = pes(0xE0, 8, 0x80, &stamp(2, 1), b"");
        let mut cut = p.clone();
        cut[8] = 40;
        assert!(matches!(close(cut).0, Closed::Dropped(Fault::Bad)));
        assert!(matches!(close(p).0, Closed::Pes(_)));
    }
}
